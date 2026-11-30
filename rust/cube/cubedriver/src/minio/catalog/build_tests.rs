use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::build::{build_folder, build_folder_checkpointed, paths, publication_rows, publish_due};
use super::READER_VERSION;
use super::tests::{segy, tdms, TdmsValue};
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::duckdb::{DuckDbConfig, DuckDbDriver};
use crate::minio::{MinioConfig, MinioDriver};
use crate::types::QueryOptions;

type Objects = Arc<Mutex<BTreeMap<String, (Vec<u8>, String)>>>;

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

/// One entry of a listing page.
enum Entry {
    Key(String, usize, String),
    Folder(String),
}

/// The prefixes of the list requests made so far, with whether each had
/// the delimiter `/`.
fn listed_prefixes(server: &MockServer) -> Vec<(String, bool)> {
    server
        .requests()
        .iter()
        .filter(|r| r.target.contains("list-type=2"))
        .map(|r| {
            let query = r.target.split_once('?').map_or("", |(_, q)| q);
            let prefix = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("prefix="))
                .map(unescape)
                .unwrap_or_default();
            (prefix, query.split('&').any(|kv| kv == "delimiter=%2F"))
        })
        .collect()
}

/// A bucket `lake` holding `objects`; lists in pages of 2 entries (keys and,
/// with the delimiter, folders), answers `GET` with `Range` from the bytes.
fn answer(objects: &Objects, r: &MockRequest) -> MockResponse {
    let (path, query) = r.target.split_once('?').unwrap_or((&r.target, ""));
    let objects = objects.lock().unwrap();
    if query.contains("list-type=2") {
        let param = |name: &str| {
            query.split('&').find_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                (k == name).then(|| unescape(v))
            })
        };
        let prefix = param("prefix").unwrap_or_default();
        let start: usize = param("continuation-token").map_or(0, |t| t.parse().unwrap());
        // Keys directly under the prefix, and (with the delimiter) the
        // next level's folders, in key order.
        let mut all: Vec<Entry> = Vec::new();
        for (k, (b, etag)) in objects.iter().filter(|(k, _)| k.starts_with(&prefix)) {
            let rest = &k[prefix.len()..];
            match rest.find('/') {
                Some(i) if param("delimiter").as_deref() == Some("/") => {
                    let folder = format!("{prefix}{}", &rest[..=i]);
                    if !all.iter().any(|e| matches!(e, Entry::Folder(f) if *f == folder)) {
                        all.push(Entry::Folder(folder));
                    }
                }
                _ => all.push(Entry::Key(k.clone(), b.len(), etag.clone())),
            }
        }
        let page = &all[start.min(all.len())..(start + 2).min(all.len())];
        let more = start + 2 < all.len();
        let contents: String = page
            .iter()
            .map(|e| match e {
                Entry::Key(k, size, etag) => format!(
                    "<Contents><Key>{}</Key><Size>{size}</Size><ETag>{etag}</ETag>\
                     <LastModified>2026-01-02T03:04:05.000Z</LastModified></Contents>",
                    escape_xml(k)
                ),
                Entry::Folder(f) => format!(
                    "<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>",
                    escape_xml(f)
                ),
            })
            .collect();
        let next = if more {
            format!(
                "<NextContinuationToken>{}</NextContinuationToken>",
                start + 2
            )
        } else {
            String::new()
        };
        let body = format!(
            "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>lake</Name>\
             <IsTruncated>{more}</IsTruncated>{next}{contents}</ListBucketResult>"
        );
        return MockResponse {
            status: 200,
            headers: vec![("content-type".into(), "application/xml".into())],
            body: body.into_bytes(),
        };
    }
    let key = unescape(path.trim_start_matches("/lake/"));
    let Some((bytes, _)) = objects.get(&key) else {
        return MockResponse {
            status: 404,
            headers: vec![],
            body: vec![],
        };
    };
    let range = r.header("range").unwrap().strip_prefix("bytes=").unwrap();
    let (a, b) = range.split_once('-').unwrap();
    let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
    MockResponse {
        status: 206,
        headers: vec![("content-type".into(), "application/octet-stream".into())],
        body: bytes[a..(b + 1).min(bytes.len())].to_vec(),
    }
}

async fn setup(files: Vec<(&str, Vec<u8>)>) -> (MockServer, Objects, MinioDriver) {
    let objects: Objects = Arc::new(Mutex::new(
        files
            .into_iter()
            .map(|(k, v)| (k.to_string(), (v, format!("etag-{k}"))))
            .collect(),
    ));
    let o = objects.clone();
    let server = MockServer::start(move |r| answer(&o, r)).await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        access_key: Some("ak".into()),
        secret_key: Some("sk".into()),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    (server, objects, driver)
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cube-catalog-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn range_gets(server: &MockServer) -> usize {
    server
        .requests()
        .iter()
        .filter(|r| r.method == "GET" && r.header("range").is_some())
        .count()
}

async fn sql(query: &str) -> Vec<Vec<Value>> {
    let duck = DuckDbDriver::new(DuckDbConfig::default()).unwrap();
    duck.query(query, &[], &QueryOptions::default())
        .await
        .unwrap()
        .rows
}

fn tdms_file() -> Vec<u8> {
    tdms(&[("SamplingFrequency[Hz]", TdmsValue::F64(1000.0))], 4, 100)
}

#[tokio::test]
async fn build_lists_every_file_and_reads_headers() {
    let (_s, _o, driver) = setup(vec![
        ("gdr/a/x.sgy", segy(true, 500, 100, 5, 3, false)),
        ("gdr/b/y.tdms", tdms_file()),
        ("gdr/z.dat", vec![1, 2, 3]),
        ("gdr/_SUCCESS", vec![]),
    ])
    .await;
    let dir = temp("lists");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(
        build_folder(&driver, "lake", "gdr", &p, 1000)
            .await
            .unwrap(),
        3
    );
    let parquet = p.parquet.display().to_string();
    let cols = sql(&format!("DESCRIBE SELECT * FROM read_parquet('{parquet}')")).await;
    let described: Vec<(String, String)> = cols
        .iter()
        .map(|r| {
            (
                r[0].as_str().unwrap().to_string(),
                r[1].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let expected = [
        ("path", "VARCHAR"),
        ("file_name", "VARCHAR"),
        ("extension", "VARCHAR"),
        ("size_bytes", "BIGINT"),
        ("last_modified", "TIMESTAMP"),
        ("format", "VARCHAR"),
        ("start_time", "TIMESTAMP"),
        ("end_time", "TIMESTAMP"),
        ("duration_s", "DOUBLE"),
        ("sample_rate_hz", "DOUBLE"),
        ("samples_per_trace", "BIGINT"),
        ("channel_count", "BIGINT"),
        ("channel_spacing_m", "DOUBLE"),
        ("gauge_length_m", "DOUBLE"),
        ("instrument", "VARCHAR"),
        ("header_json", "VARCHAR"),
        ("header_error", "VARCHAR"),
    ];
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    assert_eq!(described, expected);
    let rows = sql(&format!(
        "SELECT path, format, channel_count, header_json, header_error \
         FROM read_parquet('{parquet}') ORDER BY path"
    ))
    .await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0][0], "a/x.sgy");
    assert_eq!(rows[0][1], "segy");
    assert_eq!(rows[0][2], "3");
    assert!(rows[0][3].is_string());
    assert!(rows[0][4].is_null());
    assert_eq!(rows[1][1], "tdms");
    assert_eq!(rows[2][0], "z.dat");
    assert_eq!(rows[2][1], "file");
    assert!(rows[2][2].is_null() && rows[2][3].is_null() && rows[2][4].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn build_reuses_unchanged_files() {
    let (server, objects, driver) = setup(vec![
        ("gdr/x.sgy", segy(true, 500, 100, 5, 3, false)),
        ("gdr/y.tdms", tdms_file()),
    ])
    .await;
    let dir = temp("reuse");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    let first = range_gets(&server);
    assert!(first > 0);
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    assert_eq!(range_gets(&server), first, "nothing read again");
    objects.lock().unwrap().get_mut("gdr/x.sgy").unwrap().1 = "changed".into();
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    assert_eq!(range_gets(&server), first + 1, "only x.sgy is read again");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_bad_header_is_a_row_with_the_error() {
    let (_s, _o, driver) = setup(vec![
        ("gdr/bad.sgy", vec![0u8; 10]),
        ("gdr/empty.tdms", vec![]),
    ])
    .await;
    let dir = temp("bad");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(
        build_folder(&driver, "lake", "gdr", &p, 1000)
            .await
            .unwrap(),
        2
    );
    let rows = sql(&format!(
        "SELECT format, size_bytes, header_error FROM read_parquet('{}') ORDER BY path",
        p.parquet.display()
    ))
    .await;
    assert_eq!(rows[0][0], "segy");
    assert_eq!(rows[0][1], "10");
    assert!(rows[0][2].is_string());
    assert!(rows[1][2].is_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn max_files_cuts_the_listing() {
    let files: Vec<(String, Vec<u8>)> = (0..5)
        .map(|i| (format!("gdr/f{i}.dat"), vec![0u8]))
        .collect();
    let (_s, _o, driver) =
        setup(files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()).await;
    let dir = temp("max");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(
        build_folder(&driver, "lake", "gdr", &p, 3).await.unwrap(),
        3
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn keys_with_spaces_and_accents() {
    let (server, _o, driver) = setup(vec![(
        "gdr/ação 1/x=1.sgy",
        segy(false, 1000, 50, 5, 2, false),
    )])
    .await;
    let dir = temp("accents");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(
        build_folder(&driver, "lake", "gdr", &p, 1000)
            .await
            .unwrap(),
        1
    );
    assert!(range_gets(&server) > 0);
    let rows = sql(&format!(
        "SELECT path, channel_count, header_error FROM read_parquet('{}')",
        p.parquet.display()
    ))
    .await;
    assert_eq!(rows[0][0], "ação 1/x=1.sgy");
    assert_eq!(rows[0][1], "2");
    assert!(rows[0][2].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_empty_folder_makes_an_empty_parquet_and_a_failed_listing_keeps_the_old_one() {
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = down.clone();
    let server = MockServer::start(move |r| {
        if flag.load(std::sync::atomic::Ordering::SeqCst) {
            return MockResponse {
                status: 500,
                headers: vec![],
                body: vec![],
            };
        }
        answer(&Arc::new(Mutex::new(BTreeMap::new())), r)
    })
    .await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let dir = temp("empty");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(
        build_folder(&driver, "lake", "gdr", &p, 1000)
            .await
            .unwrap(),
        0
    );
    let rows = sql(&format!(
        "SELECT * FROM read_parquet('{}')",
        p.parquet.display()
    ))
    .await;
    assert!(rows.is_empty());
    let (parquet, index) = (
        std::fs::read(&p.parquet).unwrap(),
        std::fs::read(&p.index).unwrap(),
    );
    down.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .is_err());
    assert_eq!(std::fs::read(&p.parquet).unwrap(), parquet);
    assert_eq!(std::fs::read(&p.index).unwrap(), index);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_failed_header_is_retried_and_unsafe_rows_are_not_reused() {
    let objects: Objects = Arc::new(Mutex::new(BTreeMap::from([
        (
            "gdr/x.sgy".to_string(),
            (segy(true, 500, 100, 5, 3, false), "e1".to_string()),
        ),
        ("gdr/y.tdms".to_string(), (tdms_file(), "e2".to_string())),
    ])));
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (o, f) = (objects.clone(), fail.clone());
    let server = MockServer::start(move |r| {
        if r.target.contains("x.sgy") && f.load(std::sync::atomic::Ordering::SeqCst) {
            return MockResponse {
                status: 403,
                headers: vec![],
                body: vec![],
            };
        }
        answer(&o, r)
    })
    .await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let dir = temp("retry");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    let query = format!(
        "SELECT path, channel_count, header_error FROM read_parquet('{}') ORDER BY path",
        p.parquet.display()
    );
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    let rows = sql(&query).await;
    assert!(rows[0][2].is_string());
    let after_first = range_gets(&server);
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    let rows = sql(&query).await;
    assert_eq!(rows[0][1], "3");
    assert!(rows[0][2].is_null());
    assert_eq!(
        range_gets(&server),
        after_first + 1,
        "only the failed file is read again"
    );
    // Same ETag, new size: read again.
    objects.lock().unwrap().get_mut("gdr/x.sgy").unwrap().0 = segy(true, 500, 100, 5, 5, false);
    let before = range_gets(&server);
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    assert_eq!(range_gets(&server), before + 1);
    assert_eq!(sql(&query).await[0][1], "5");
    // No ETag: never reused.
    objects.lock().unwrap().get_mut("gdr/y.tdms").unwrap().1 = String::new();
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    let before = range_gets(&server);
    build_folder(&driver, "lake", "gdr", &p, 1000)
        .await
        .unwrap();
    assert!(range_gets(&server) > before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_out_of_range_time_is_null_and_the_folder_builds() {
    let mut far = segy(true, 500, 100, 5, 3, false);
    // First trace header year 20000: chrono takes it, DuckDB would not.
    far[3600 + 156..3600 + 158].copy_from_slice(&20000u16.to_be_bytes());
    let (_s, _o, driver) = setup(vec![
        ("gdr/far.sgy", far),
        ("gdr/ok.sgy", segy(true, 500, 100, 5, 3, false)),
    ])
    .await;
    let dir = temp("far");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert_eq!(build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap(), 2);
    let rows = sql(&format!(
        "SELECT path, start_time IS NULL, end_time IS NULL, channel_count \
         FROM read_parquet('{}') ORDER BY path",
        p.parquet.display()
    ))
    .await;
    assert_eq!(rows[0][0], "far.sgy");
    assert_eq!(rows[0][1], true);
    assert_eq!(rows[0][2], true);
    assert_eq!(rows[0][3], "3");
    assert_eq!(rows[1][1], false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn an_unchanged_build_writes_nothing_but_is_fresh() {
    use std::os::unix::fs::MetadataExt;
    let (server, _o, driver) = setup(vec![
        ("gdr/x.sgy", segy(true, 500, 100, 5, 3, false)),
        ("gdr/z.dat", vec![1]),
    ])
    .await;
    let dir = temp("unchanged");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    let inode = |f: &std::path::Path| std::fs::metadata(f).unwrap().ino();
    let (parquet, index) = (inode(&p.parquet), inode(&p.index));
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&p.parquet)
        .unwrap()
        .set_modified(hour_ago)
        .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&p.index)
        .unwrap()
        .set_modified(hour_ago)
        .unwrap();
    let gets = range_gets(&server);
    assert_eq!(build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap(), 2);
    assert_eq!(range_gets(&server), gets);
    assert_eq!((inode(&p.parquet), inode(&p.index)), (parquet, index), "nothing rewritten");
    let age = std::fs::metadata(&p.parquet)
        .unwrap()
        .modified()
        .unwrap()
        .elapsed()
        .unwrap();
    assert!(age < std::time::Duration::from_secs(60), "the Parquet counts as fresh");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_truncated_file_is_not_read_again() {
    let (server, _o, driver) = setup(vec![("gdr/bad.sgy", vec![0u8; 10])]).await;
    let dir = temp("truncated");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    let first = range_gets(&server);
    assert!(first > 0);
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    assert_eq!(range_gets(&server), first, "a format error is the file's own");
    let rows = sql(&format!(
        "SELECT header_error FROM read_parquet('{}')",
        p.parquet.display()
    ))
    .await;
    assert!(rows[0][0].is_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_late_failure_keeps_the_reads() {
    let (server, _o, driver) = setup(vec![
        ("gdr/x.sgy", segy(true, 500, 100, 5, 3, false)),
        ("gdr/y.tdms", tdms_file()),
    ])
    .await;
    let dir = temp("late");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    // A directory where the Parquet goes: the last step fails.
    std::fs::create_dir_all(p.parquet.join("blocker")).unwrap();
    assert!(build_folder(&driver, "lake", "gdr", &p, 1000).await.is_err());
    let first = range_gets(&server);
    assert!(first > 0);
    std::fs::remove_dir_all(&p.parquet).unwrap();
    assert_eq!(build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap(), 2);
    assert_eq!(range_gets(&server), first, "the reads of the failed build are reused");
    assert_eq!(
        sql(&format!("SELECT count(*) FROM read_parquet('{}')", p.parquet.display())).await[0][0],
        "2"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_unwritable_cache_dir_fails_before_listing() {
    let (server, _o, driver) = setup(vec![("gdr/z.dat", vec![1])]).await;
    let dir = temp("unwritable");
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"a file, not a directory").unwrap();
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    assert!(build_folder(&driver, "lake", "gdr", &p, 1000).await.is_err());
    assert!(server.requests().is_empty(), "nothing listed");
    let _ = std::fs::remove_file(&dir);
}

#[tokio::test]
async fn a_folder_name_with_glob_characters() {
    let (_s, _o, driver) = setup(vec![("run[1]/x.sgy", segy(true, 500, 100, 5, 3, false))]).await;
    let dir = temp("glob");
    let p = paths(&dir, &driver.listing_key(), "lake", "run[1]");
    let name = p.parquet.file_name().unwrap().to_string_lossy().into_owned();
    assert!(!name.contains(['[', ']']), "{name}");
    assert_eq!(build_folder(&driver, "lake", "run[1]", &p, 1000).await.unwrap(), 1);
    let rows = sql(&format!(
        "SELECT path, channel_count FROM read_parquet('{}')",
        p.parquet.display()
    ))
    .await;
    assert_eq!(rows, vec![vec![Value::from("x.sgy"), Value::from("3")]]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_index_in_the_old_array_format_is_reused() {
    let (server, _o, driver) = setup(vec![("gdr/x.sgy", segy(true, 500, 100, 5, 3, false))]).await;
    let dir = temp("old-index");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    let lines: Vec<Value> = std::fs::read_to_string(&p.index)
        .unwrap()
        .lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            v.as_object_mut().unwrap().remove("permanent");
            v
        })
        .collect();
    std::fs::write(&p.index, serde_json::to_vec(&lines).unwrap()).unwrap();
    let gets = range_gets(&server);
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    assert_eq!(range_gets(&server), gets);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_row_of_an_older_reader_is_read_again_but_a_file_row_is_not() {
    let (server, _o, driver) = setup(vec![
        ("gdr/x.sgy", segy(true, 500, 100, 5, 3, false)),
        ("gdr/notes.txt", vec![1u8]),
    ])
    .await;
    let dir = temp("reader-version");
    let p = paths(&dir, &driver.listing_key(), "lake", "gdr");
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    let lines: Vec<Value> = std::fs::read_to_string(&p.index)
        .unwrap()
        .lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["reader_version"], READER_VERSION);
            v.as_object_mut().unwrap().remove("reader_version");
            v
        })
        .collect();
    let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
    std::fs::write(&p.index, text.join("\n") + "\n").unwrap();
    let gets = range_gets(&server);
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    assert!(range_gets(&server) > gets, "the sgy row is read again");
    let gets = range_gets(&server);
    build_folder(&driver, "lake", "gdr", &p, 1000).await.unwrap();
    assert_eq!(range_gets(&server), gets, "current rows are kept");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn walk_lists_every_depth_once() {
    let (server, _o, driver) = setup(vec![
        ("das/a.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/x/b.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/x/c.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/x/d.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/x/y/e.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/z/f.dat", vec![1]),
    ])
    .await;
    let dir = temp("walk");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 6);
    let rows = sql(&format!("SELECT path FROM read_parquet('{}')", p.parquet.display())).await;
    let found: Vec<&str> = rows.iter().map(|r| r[0].as_str().unwrap()).collect();
    assert_eq!(
        found,
        vec!["a.sgy", "x/b.sgy", "x/c.sgy", "x/d.sgy", "x/y/e.sgy", "z/f.dat"],
        "every file once, in key order"
    );
    // A fast whole listing of the root: no level listing at all.
    let listed = listed_prefixes(&server);
    assert!(
        listed.iter().all(|(p, delimited)| p == "das/" && !*delimited),
        "{listed:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn walk_hides_markers_and_hidden_keys() {
    let (_s, _o, driver) = setup(vec![
        ("das/x/", vec![]),
        ("das/x/b.dat", vec![1]),
        ("das/_staging/c.dat", vec![1]),
        ("das/.x", vec![1]),
        ("das/a.dat", vec![1]),
    ])
    .await;
    let dir = temp("walk-hidden");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 2);
    let rows = sql(&format!("SELECT path FROM read_parquet('{}')", p.parquet.display())).await;
    assert_eq!(rows, vec![vec![Value::from("a.dat")], vec![Value::from("x/b.dat")]]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn walk_stops_at_the_cap() {
    let files: Vec<(String, Vec<u8>)> = ["p", "q", "r"]
        .iter()
        .flat_map(|d| (0..3).map(move |i| (format!("das/{d}/f{i}.dat"), vec![0u8])))
        .take(7)
        .collect();
    let (server, _o, driver) =
        setup(files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()).await;
    let dir = temp("walk-cap");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 3).await.unwrap(), 3);
    let rows = sql(&format!("SELECT count(*) FROM read_parquet('{}')", p.parquet.display())).await;
    assert_eq!(rows[0][0], "3");
    let lists = listed_prefixes(&server).len();
    // The whole listing is 4 pages of 2: after the second, 4 files are
    // found and no page more is asked for.
    assert!(lists <= 2, "{lists} list requests");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn failed_page_keeps_previous_catalog() {
    let objects: Objects = Arc::new(Mutex::new(
        [
            ("das/a.sgy", segy(true, 500, 100, 5, 3, false)),
            ("das/x/b.sgy", segy(true, 500, 100, 5, 3, false)),
            ("das/x/c.dat", vec![1]),
            ("das/z/f.dat", vec![1]),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), (v, format!("etag-{k}"))))
        .collect(),
    ));
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (o, f) = (objects.clone(), fail.clone());
    let server = MockServer::start(move |r| {
        // The second page of the root's whole listing.
        if f.load(std::sync::atomic::Ordering::SeqCst)
            && r.target.contains("list-type=2")
            && r.target.contains("continuation-token=")
        {
            return MockResponse {
                status: 500,
                headers: vec![],
                body: vec![],
            };
        }
        answer(&o, r)
    })
    .await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let dir = temp("failed-page");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 4);
    let (parquet, index) = (std::fs::read(&p.parquet).unwrap(), std::fs::read(&p.index).unwrap());
    // Not "unchanged": a file of the failing page (a.sgy, x/b.sgy | x/c.dat,
    // z/f.dat) changed.
    objects.lock().unwrap().get_mut("das/z/f.dat").unwrap().1 = "changed".into();
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(build_folder(&driver, "lake", "das", &p, 1000).await.is_err());
    assert_eq!(std::fs::read(&p.parquet).unwrap(), parquet);
    assert_eq!(std::fs::read(&p.index).unwrap(), index);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_subfolder_of_many_pages_is_listed_whole() {
    let files: Vec<(String, Vec<u8>)> = (0..7)
        .map(|i| (format!("das/x/f{i}.dat"), vec![0u8]))
        .chain([("das/a.dat".to_string(), vec![0u8])])
        .collect();
    let (_s, _o, driver) =
        setup(files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()).await;
    let dir = temp("walk-pages");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 8);
    let rows = sql(&format!(
        "SELECT count(DISTINCT path) FROM read_parquet('{}')",
        p.parquet.display()
    ))
    .await;
    assert_eq!(rows[0][0], "8");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_rebuild_drops_deleted_files() {
    let (_s, objects, driver) = setup(vec![
        ("das/a.dat", vec![1]),
        ("das/x/b.sgy", segy(true, 500, 100, 5, 3, false)),
        ("das/x/c.dat", vec![1]),
    ])
    .await;
    let dir = temp("walk-deleted");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 3);
    {
        let mut objects = objects.lock().unwrap();
        objects.remove("das/x/c.dat");
        objects.get_mut("das/x/b.sgy").unwrap().1 = "changed".into();
    }
    // b.sgy is read again: a publication comes before the final Parquet.
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 2);
    let rows = sql(&format!("SELECT path FROM read_parquet('{}')", p.parquet.display())).await;
    assert_eq!(rows, vec![vec![Value::from("a.dat")], vec![Value::from("x/b.sgy")]]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publish_due_rule() {
    use std::time::Duration;
    assert!(!publish_due(0, Duration::ZERO, false));
    assert!(publish_due(1, Duration::ZERO, false));
    assert!(!publish_due(10, Duration::from_secs(10), true));
    assert!(publish_due(10, Duration::from_secs(31), true));
}

#[tokio::test]
async fn a_checkpoint_keeps_the_rows_not_reached_yet() {
    let objects: Objects = Arc::new(Mutex::new(
        [
            ("das/a.sgy", segy(true, 500, 100, 5, 3, false)),
            ("das/x/b.sgy", segy(true, 500, 100, 5, 3, false)),
            ("das/x/c.sgy", segy(true, 500, 100, 5, 3, false)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), (v, format!("etag-{k}"))))
        .collect(),
    ));
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (o, f) = (objects.clone(), fail.clone());
    let server = MockServer::start(move |r| {
        // The second page of the root's whole listing.
        if f.load(std::sync::atomic::Ordering::SeqCst)
            && r.target.contains("list-type=2")
            && r.target.contains("continuation-token=")
        {
            return MockResponse {
                status: 500,
                headers: vec![],
                body: vec![],
            };
        }
        answer(&o, r)
    })
    .await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let dir = temp("checkpoint-unseen");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 3);
    // a.sgy is read again and checkpointed; then the page of x/c.sgy fails
    // (pages: a.sgy, x/b.sgy | x/c.sgy).
    objects.lock().unwrap().get_mut("das/a.sgy").unwrap().1 = "changed".into();
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(build_folder_checkpointed(&driver, "lake", "das", &p, 1000, 1).await.is_err());
    let index: Vec<Value> = std::fs::read_to_string(&p.index)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut keys: Vec<(&str, &str)> = index
        .iter()
        .map(|e| (e["key"].as_str().unwrap(), e["etag"].as_str().unwrap()))
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            ("das/a.sgy", "changed"),
            ("das/x/b.sgy", "etag-das/x/b.sgy"),
            ("das/x/c.sgy", "etag-das/x/c.sgy"),
        ],
        "the checkpoint holds the new read and the rows not reached"
    );
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let gets = range_gets(&server);
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 3);
    assert_eq!(range_gets(&server), gets, "nothing read again");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_walk_lists_on_while_the_receiver_is_full() {
    use futures::StreamExt;
    let files: Vec<(String, Vec<u8>)> = ["p", "q", "r"]
        .iter()
        .flat_map(|d| (0..3).map(move |i| (format!("das/{d}/f{i}.dat"), vec![0u8])))
        .collect();
    let (server, _o, driver) =
        setup(files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()).await;
    let (tx, mut rx) = futures::channel::mpsc::channel(0);
    let walk = driver.walk("lake", "das/", 1000, tx);
    let receive = async {
        // Nothing taken until every page was asked for: 9 keys in pages
        // of 2.
        for _ in 0..250 {
            if listed_prefixes(&server).len() >= 5 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let pages = listed_prefixes(&server).len();
        let mut keys = Vec::new();
        while let Some(o) = rx.next().await {
            keys.push(o.key);
        }
        (pages, keys)
    };
    let (walked, (pages, mut keys)) = futures::join!(walk, receive);
    assert!(!walked.unwrap(), "not cut");
    assert_eq!(pages, 5, "every page asked for while the receiver was full");
    keys.sort();
    let mut expected: Vec<String> = files.into_iter().map(|(k, _)| k).collect();
    expected.sort();
    assert_eq!(keys, expected);
}

/// `name`'s value in the request's query.
fn query_param(r: &MockRequest, name: &str) -> Option<String> {
    let query = r.target.split_once('?')?.1;
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| unescape(v))
    })
}

/// A whole (no delimiter) list request of `prefix`.
fn recursive_list(r: &MockRequest, prefix: &str) -> bool {
    r.target.contains("list-type=2")
        && query_param(r, "delimiter").is_none()
        && query_param(r, "prefix").as_deref() == Some(prefix)
}

/// `setup` with `hang` answering after 2 s the requests it picks, and a
/// recursive page timeout of 300 ms.
async fn setup_slow(
    files: Vec<(&str, Vec<u8>)>,
    hang: impl Fn(&MockRequest) -> bool + Send + Sync + 'static,
) -> (MockServer, MinioDriver) {
    let objects: Objects = Arc::new(Mutex::new(
        files
            .into_iter()
            .map(|(k, v)| (k.to_string(), (v, format!("etag-{k}"))))
            .collect(),
    ));
    let server = MockServer::start(move |r| {
        if hang(r) {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        answer(&objects, r)
    })
    .await;
    let mut driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    driver.set_recursive_page_timeout(std::time::Duration::from_millis(300));
    (server, driver)
}

fn split_files() -> Vec<(&'static str, Vec<u8>)> {
    [
        "das/a.dat",
        "das/b.dat",
        "das/x/c.dat",
        "das/x/d.dat",
        "das/x/e.dat",
        "das/x/y/g.dat",
        "das/z/f.dat",
    ]
    .into_iter()
    .map(|k| (k, vec![1u8]))
    .collect()
}

async fn catalog_paths(p: &super::build::CatalogPaths) -> Vec<String> {
    sql(&format!("SELECT path FROM read_parquet('{}')", p.parquet.display()))
        .await
        .iter()
        .map(|r| r[0].as_str().unwrap().to_string())
        .collect()
}

const SPLIT_PATHS: [&str; 7] = ["a.dat", "b.dat", "x/c.dat", "x/d.dat", "x/e.dat", "x/y/g.dat", "z/f.dat"];

// The slow answers block a runtime thread: more than one is needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_whole_listing_is_listed_folder_by_folder() {
    let (server, driver) = setup_slow(split_files(), |r| {
        recursive_list(r, "das/") && query_param(r, "continuation-token").is_none()
    })
    .await;
    let dir = temp("split-root");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 7);
    assert_eq!(catalog_paths(&p).await, SPLIT_PATHS);
    let listed = listed_prefixes(&server);
    assert!(listed.contains(&("das/".to_string(), true)), "{listed:?}");
    // The subfolders are tried whole first, and answer.
    assert!(listed.contains(&("das/x/".to_string(), false)), "{listed:?}");
    assert!(!listed.contains(&("das/x/".to_string(), true)), "{listed:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_whole_listing_slow_after_its_first_page_sends_no_key_twice() {
    // Page 1 of das/ (a.dat, b.dat) answers; page 2 is slow.
    let (server, driver) = setup_slow(split_files(), |r| {
        recursive_list(r, "das/") && query_param(r, "continuation-token").is_some()
    })
    .await;
    let dir = temp("split-later");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 7);
    assert_eq!(catalog_paths(&p).await, SPLIT_PATHS, "every file once");
    assert!(listed_prefixes(&server).contains(&("das/".to_string(), true)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fast_whole_listing_makes_no_level_listing() {
    let objects: Objects = Arc::new(Mutex::new(
        split_files()
            .into_iter()
            .map(|(k, v)| (k.to_string(), (v, format!("etag-{k}"))))
            .collect(),
    ));
    let server = MockServer::start(move |r| {
        if query_param(r, "delimiter").is_some() {
            return MockResponse {
                status: 500,
                headers: vec![],
                body: vec![],
            };
        }
        answer(&objects, r)
    })
    .await;
    let driver = MinioDriver::new(MinioConfig {
        endpoint: server.endpoint.clone(),
        region: "us-east-1".into(),
        ..Default::default()
    })
    .unwrap();
    let dir = temp("no-split");
    let p = paths(&dir, &driver.listing_key(), "lake", "das");
    assert_eq!(build_folder(&driver, "lake", "das", &p, 1000).await.unwrap(), 7);
    assert_eq!(catalog_paths(&p).await, SPLIT_PATHS);
    let listed = listed_prefixes(&server);
    assert!(listed.iter().all(|(_, delimited)| !*delimited), "{listed:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_publication_holds_at_most_max_rows() {
    let rows = |listed: &[&'static str], unseen: &[&'static str], max| {
        publication_rows(listed.iter().copied(), unseen.iter().copied(), |k| k, max)
    };
    // Listed rows always; the unseen previous ones fill the room by key.
    assert_eq!(rows(&["d", "b"], &["e", "a", "c"], 4), vec!["a", "b", "c", "d"]);
    assert_eq!(rows(&["d", "b"], &["e", "a", "c"], 2), vec!["b", "d"]);
    assert_eq!(rows(&["b"], &["a"], 10), vec!["a", "b"]);
    assert_eq!(rows(&["c", "a", "b"], &[], 2).len(), 2);
}
