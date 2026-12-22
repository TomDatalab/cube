use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use super::catalog::{catalog, problems, Connector};
use super::*;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::files::Remote;

/// A throwaway RSA key (tests only): a Google service account's.
const TEST_KEY: &str = include_str!("test_key.pem");

fn leak(c: Connector) -> &'static Connector {
    Box::leak(Box::new(c))
}

fn connector_of(spec: Value) -> &'static Connector {
    leak(serde_json::from_value(spec).expect("a connector"))
}

fn remote(c: &'static Connector, values: &[(&str, &str)], server: &MockServer, cache: &std::path::Path) -> RestRemote {
    let config = RestConfig {
        connector: c,
        values: values.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        max_rows: 1000,
        refresh_minutes: 60,
        days: 30,
        cache_root: cache.to_path_buf(),
    };
    RestRemote::new(config).with_redirect(&server.endpoint)
}

fn ok(body: Value) -> MockResponse {
    MockResponse::json(200, "application/json", body)
}

fn query_of(r: &MockRequest) -> HashMap<String, String> {
    let url = url::Url::parse(&format!("http://x{}", r.target)).unwrap();
    url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn temp() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rest-test-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn rand_suffix() -> u64 {
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(1, Ordering::SeqCst) as u64 * 7919 + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos() as u64
}

// --- the catalog -----------------------------------------------------------

#[test]
fn every_connector_of_the_catalog_is_sound() {
    let all: Vec<String> = catalog().iter().flat_map(problems).collect();
    assert!(all.is_empty(), "{all:#?}");
    let specials = ["kafka", "kinesis", "pubsub", "pulsar", "crowdstrike", "amplitude"];
    for c in catalog() {
        if let Some(s) = &c.special {
            assert!(specials.contains(&s.as_str()), "{}: special {s}", c.id);
        }
        assert!(!c.docs.is_empty(), "{}: no instructions", c.id);
        assert!(["business", "marketing", "productivity", "security", "streaming", "web3"].contains(&c.category.as_str()), "{}", c.id);
    }
}

#[test]
fn the_type_lists_name_the_catalog() {
    let ids: Vec<&str> = catalog().iter().map(|c| c.id.as_str()).collect();
    assert_eq!(crate::factory::REST_DB_TYPES, &ids[..]);
    for id in &ids {
        assert!(!crate::factory::KNOWN_DB_TYPES.contains(id), "{id} is a type twice");
    }
}

#[test]
fn a_setting_is_read_from_its_variable() {
    assert_eq!(env_var("m365_audit", "tenant_id"), "CUBEJS_DB_M365_AUDIT_TENANT_ID");
    let mut env = HashMap::new();
    env.insert("CUBEJS_DB_HUBSPOT_TOKEN".to_string(), "pat-1".to_string());
    env.insert("CUBEJS_DB_HUBSPOT_MAX_ROWS".to_string(), "50".to_string());
    let config = RestConfig::from_env_source("hubspot", &crate::config::DriverConfig::default(), &env).unwrap();
    assert_eq!(config.values["token"], "pat-1");
    assert_eq!(config.max_rows, 50);
    assert_eq!(config.refresh_minutes, 60);
    let missing = RestConfig::from_env_source("jira", &crate::config::DriverConfig::default(), &env).unwrap_err().to_string();
    assert!(missing.contains("CUBEJS_DB_JIRA_SITE"), "{missing}");
}

// --- templates and rows ----------------------------------------------------

#[test]
fn templates_fill_values_and_encode_path_segments() {
    let vars = Vars::new([("vhost".to_string(), "/".to_string()), ("repo".to_string(), "acme/web".to_string())].into(), 30, 10);
    assert_eq!(vars.render_path("/api/queues/${vhost}/q").unwrap(), "/api/queues/%2F/q");
    assert_eq!(vars.render_path("/repos/${raw:repo}/commits").unwrap(), "/repos/acme/web/commits");
    assert_eq!(vars.render("a ${repo} #").unwrap(), "a acme/web #");
    assert!(vars.render("${nothing}").is_err());
    let body = vars.render_value(&json!({"n": "${num:max_rows}", "q": "query { x(id: ${num:max_rows}) }"})).unwrap();
    assert_eq!(body, json!({"n": 10, "q": "query { x(id: 10) }"}));
}

#[test]
fn nested_records_become_stable_columns() {
    let row = flatten(&json!({"id": 1, "properties": {"name": "A", "owner": {"id": 7, "deep": {"x": {"y": 1}}}}, "tags": ["a", "b"], "none": null}));
    assert_eq!(row["id"], json!(1));
    assert_eq!(row["properties_name"], json!("A"));
    assert_eq!(row["properties_owner_id"], json!(7));
    assert_eq!(row["properties_owner_deep"], json!("{\"x\":{\"y\":1}}"));
    assert_eq!(row["tags"], json!("[\"a\",\"b\"]"));
    assert_eq!(row["none"], Value::Null);
    assert_eq!(flatten(&json!(5))["value"], json!(5));
    let by_key = records_at(&json!({"products": {"1": {"name": "A"}, "2": 3}}), "/products/*");
    assert_eq!(by_key, vec![json!({"name": "A", "_key": "1"}), json!({"_key": "2", "value": 3})]);
}

#[test]
fn the_next_link_is_read_from_the_header() {
    assert_eq!(
        next_link(r#"<https://x/a?page=1>; rel="prev", <https://x/a?page=3>; rel="next""#).as_deref(),
        Some("https://x/a?page=3")
    );
    assert_eq!(next_link(r#"<https://x/a?page=1>; rel="self""#), None);
}

// --- paging ----------------------------------------------------------------

fn one_table(paging: Value, extra: Value) -> &'static Connector {
    let mut table = json!({"name": "items", "path": "/items", "records": "/items", "pagination": paging});
    if let (Some(t), Some(e)) = (table.as_object_mut(), extra.as_object()) {
        t.extend(e.clone());
    }
    connector_of(json!({
        "id": "t", "title": "T", "category": "business", "color": "#000000", "mono": "T", "docs": "t",
        "base": "https://api.example.com/v1", "auth": {"kind": "bearer", "token": "${token}"},
        "settings": [{"key": "token", "title": "Token", "secret": true}],
        "tables": [table]
    }))
}

async fn read(c: &'static Connector, server: &MockServer) -> Vec<serde_json::Map<String, Value>> {
    let r = remote(c, &[("token", "tk")], server, &temp());
    r.rows(&c.tables[0], &r.vars()).await.unwrap()
}

#[tokio::test]
async fn a_cursor_pages_until_none_and_stops_on_a_repeated_one() {
    let server = MockServer::start(|r| {
        let q = query_of(r);
        match q.get("after").map(String::as_str) {
            None => ok(json!({"items": [{"id": 1}], "next": "c2"})),
            Some("c2") => ok(json!({"items": [{"id": 2}], "next": "c3"})),
            // An API that keeps answering the same cursor.
            Some(_) => ok(json!({"items": [{"id": 3}], "next": "c3"})),
        }
    })
    .await;
    let rows = read(one_table(json!({"kind": "cursor", "param": "after", "from": "/next"}), json!({})), &server).await;
    assert_eq!(rows.iter().map(|r| r["id"].clone()).collect::<Vec<_>>(), vec![json!(1), json!(2), json!(3)]);
    assert_eq!(server.requests().len(), 3);
    assert_eq!(server.requests()[0].header("authorization"), Some("Bearer tk"));
    assert!(server.requests()[0].target.starts_with("/v1/items"));
}

#[tokio::test]
async fn a_more_flag_that_stays_true_does_not_loop_forever() {
    // The same page again and again, `has_more` always true.
    let server = MockServer::start(|_| ok(json!({"items": [{"id": 1}], "has_more": true, "next": "same"}))).await;
    let rows = read(one_table(json!({"kind": "cursor", "param": "c", "from": "/next", "more": "/has_more"}), json!({})), &server).await;
    assert_eq!(rows.len(), 1);
    assert!(server.requests().len() <= 2);
}

#[tokio::test]
async fn next_urls_and_link_headers_are_followed() {
    let server = MockServer::start(|r| {
        if r.target.contains("p=2") {
            ok(json!({"items": [{"id": 2}]})).with_header("Link", r#"<http://x/v1/items?p=3>; rel="prev""#)
        } else {
            ok(json!({"items": [{"id": 1}], "next": "/v1/items?p=2"})).with_header("Link", r#"</v1/items?p=2>; rel="next""#)
        }
    })
    .await;
    assert_eq!(read(one_table(json!({"kind": "next_url", "from": "/next"}), json!({})), &server).await.len(), 2);
    assert_eq!(read(one_table(json!({"kind": "link_header"}), json!({})), &server).await.len(), 2);
}

#[tokio::test]
async fn pages_and_offsets_end_on_a_short_page() {
    let server = MockServer::start(|r| {
        let q = query_of(r);
        let at: u64 = q.get("offset").or(q.get("page")).and_then(|v| v.parse().ok()).unwrap_or(0);
        let n = if at < 2 { 2 } else { 1 };
        ok(json!({"items": (0..n).map(|i| json!({"at": at, "i": i})).collect::<Vec<_>>()}))
    })
    .await;
    let rows = read(one_table(json!({"kind": "offset", "param": "offset", "size_param": "limit", "size": 2}), json!({})), &server).await;
    assert_eq!(rows.len(), 3);
    assert_eq!(query_of(&server.requests()[0])["limit"], "2");
    let rows = read(one_table(json!({"kind": "page", "param": "page", "start": 0, "size_param": "per", "size": 2}), json!({})), &server).await;
    assert_eq!(rows.len(), 5);
}

#[tokio::test]
async fn the_page_number_can_go_into_a_query_text() {
    let server = MockServer::start(|r| {
        let q = query_of(r);
        let text = q["query"].clone();
        ok(json!({"QueryResponse": {"Customer": if text.contains("startposition 1 ") { vec![json!({"Id": 1})] } else { vec![] }}}))
    })
    .await;
    let c = one_table(
        json!({"kind": "offset", "param": "", "start": 1, "size": 1000}),
        json!({"query": {"query": "select * from Customer startposition ${offset} maxresults 1000"}, "records": "/QueryResponse/Customer"}),
    );
    assert_eq!(read(c, &server).await.len(), 1);
    assert_eq!(server.requests().len(), 2);
    assert!(!server.requests()[0].target.contains("&=1"), "{}", server.requests()[0].target);
}

#[tokio::test]
async fn a_body_cursor_is_left_out_first_then_sent() {
    let server = MockServer::start(|r| {
        let body = r.json();
        match body.get("start_cursor") {
            None => ok(json!({"results": [{"id": "a"}], "next_cursor": "n2", "has_more": true})),
            Some(c) if c == "n2" => ok(json!({"results": [{"id": "b"}], "next_cursor": null, "has_more": false})),
            Some(other) => ok(json!({"error": other})),
        }
    })
    .await;
    let c = one_table(
        json!({"kind": "body_cursor", "from": "/next_cursor", "more": "/has_more", "omit_first": true}),
        json!({"method": "post", "records": "/results", "body": {"page_size": 100, "start_cursor": "${cursor}"}}),
    );
    let rows = read(c, &server).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(server.requests()[0].json(), json!({"page_size": 100}));
    assert_eq!(server.requests()[0].header("content-type"), Some("application/json"));
}

#[tokio::test]
async fn graphql_pages_with_another_query_after_the_first() {
    let server = MockServer::start(|r| {
        let q = r.json()["query"].as_str().unwrap_or_default().to_string();
        if q.contains("next_items_page") {
            assert!(q.contains("cursor: \"k1\""), "{q}");
            ok(json!({"data": {"next_items_page": {"cursor": null, "items": [{"id": 2}]}}}))
        } else {
            ok(json!({"data": {"boards": [{"items_page": {"cursor": "k1", "items": [{"id": 1}]}}]}}))
        }
    })
    .await;
    let c = one_table(
        json!({"kind": "body_cursor", "from": "/data/boards/0/items_page/cursor",
               "next_body": {"query": "query { next_items_page(cursor: \"${cursor}\") { cursor items { id } } }"},
               "next_records": "/data/next_items_page/items", "next_from": "/data/next_items_page/cursor"}),
        json!({"method": "post", "records": "/data/boards/0/items_page/items", "body": {"query": "query { boards { items_page { cursor items { id } } } }"}}),
    );
    assert_eq!(read(c, &server).await.len(), 2);
}

// --- parents ----------------------------------------------------------------

#[tokio::test]
async fn a_table_per_parent_names_the_parent_and_skips_refused_ones() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/v1/projects/p2/") {
            MockResponse::json(404, "application/json", json!({"message": "gone"}))
        } else if r.target.starts_with("/v1/projects/") {
            ok(json!({"items": [{"task": r.target.split('/').nth(3)}]}))
        } else {
            ok(json!({"data": [{"gid": "p1"}, {"gid": "p2"}, {"gid": "p3"}]}))
        }
    })
    .await;
    let c = connector_of(json!({
        "id": "t", "title": "T", "category": "business", "color": "#000000", "mono": "T", "docs": "t",
        "base": "https://api.example.com/v1", "auth": {"kind": "none"}, "settings": [],
        "tables": [
            {"name": "projects", "path": "/projects", "records": "/data", "hidden": true},
            {"name": "tasks", "path": "/projects/${each}/tasks", "records": "/items", "each": {"table": "projects", "field": "/gid"}}
        ]
    }));
    let r = remote(c, &[], &server, &temp());
    let rows = r.rows(&c.tables[1], &r.vars()).await.unwrap();
    assert_eq!(rows.iter().map(|r| r["_parent"].clone()).collect::<Vec<_>>(), vec![json!("p1"), json!("p3")]);
    let listed = r.list().await.unwrap();
    assert_eq!(listed.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["tasks.ndjson"]);
}

#[tokio::test]
async fn ndjson_lines_are_kept_by_their_pointer() {
    let server = MockServer::start(|_| MockResponse {
        status: 200,
        headers: vec![],
        body: b"{\"attackData\":{\"rule\":\"1\"}}\n{\"attackData\":{\"rule\":\"2\"}}\n{\"total\":2,\"offset\":\"x\"}\n".to_vec(),
    })
    .await;
    let c = one_table(json!({"kind": "none"}), json!({"format": "ndjson", "records": "/attackData"}));
    let rows = read(c, &server).await;
    assert_eq!(rows.iter().map(|r| r["attackData_rule"].clone()).collect::<Vec<_>>(), vec![json!("1"), json!("2")]);
}

// --- logging in -------------------------------------------------------------

fn oauth_connector(kind: &str) -> &'static Connector {
    let auth = if kind == "refresh" {
        json!({"kind": "oauth_refresh", "token_url": "https://login.example.com/token", "client_id": "${client_id}", "client_secret": "${client_secret}", "refresh_token": "${refresh_token}"})
    } else {
        json!({"kind": "oauth_client_credentials", "token_url": "https://login.example.com/token", "client_id": "${client_id}", "client_secret": "${client_secret}", "scope": "read"})
    };
    connector_of(json!({
        "id": "o", "title": "O", "category": "business", "color": "#000000", "mono": "O", "docs": "o",
        "base": "https://api.example.com", "auth": auth,
        "settings": [{"key": "client_id", "title": "id"}, {"key": "client_secret", "title": "s", "secret": true}, {"key": "refresh_token", "title": "r", "secret": true, "optional": true}],
        "tables": [{"name": "items", "path": "/items", "records": "/items", "pagination": {"kind": "cursor", "param": "c", "from": "/next"}}]
    }))
}

#[tokio::test]
async fn a_401_in_the_middle_asks_for_a_new_token_once() {
    let tokens = Arc::new(AtomicUsize::new(0));
    let issued = tokens.clone();
    let server = MockServer::start(move |r| {
        if r.target.starts_with("/token") {
            let n = issued.fetch_add(1, Ordering::SeqCst) + 1;
            return ok(json!({"access_token": format!("t{n}"), "expires_in": 3600}));
        }
        let auth = r.header("authorization").unwrap_or_default().to_string();
        match query_of(r).get("c").map(String::as_str) {
            None => ok(json!({"items": [{"id": 1}], "next": "p2"})),
            // The first token expired between two pages.
            Some(_) if auth == "Bearer t1" => MockResponse::json(401, "application/json", json!({"message": "expired"})),
            Some(_) => ok(json!({"items": [{"id": 2}]})),
        }
    })
    .await;
    let c = oauth_connector("cc");
    let r = remote(c, &[("client_id", "id"), ("client_secret", "s"), ("refresh_token", "")], &server, &temp());
    let rows = r.rows(&c.tables[0], &r.vars()).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(tokens.load(Ordering::SeqCst), 2);
    let login = server.requests().into_iter().find(|q| q.target.starts_with("/token")).unwrap();
    let form = String::from_utf8(login.body).unwrap();
    assert!(form.contains("grant_type=client_credentials") && form.contains("scope=read"), "{form}");
}

#[tokio::test]
async fn a_second_401_fails_with_the_status() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/token") {
            ok(json!({"access_token": "t", "expires_in": 3600}))
        } else {
            MockResponse::json(401, "application/json", json!({"message": "no access"}))
        }
    })
    .await;
    let c = oauth_connector("cc");
    let r = remote(c, &[("client_id", "id"), ("client_secret", "s"), ("refresh_token", "")], &server, &temp());
    let e = r.rows(&c.tables[0], &r.vars()).await.unwrap_err().to_string();
    assert!(e.contains("(401)") && e.contains("no access"), "{e}");
}

#[tokio::test]
async fn a_rotated_refresh_token_outlives_a_restart() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/token") {
            let form = String::from_utf8(r.body.clone()).unwrap();
            let used = form.split('&').find_map(|p| p.strip_prefix("refresh_token=")).unwrap_or_default().to_string();
            let next = format!("{used}x");
            ok(json!({"access_token": format!("a-{used}"), "refresh_token": next, "expires_in": 3600}))
        } else {
            ok(json!({"items": [{"auth": r.header("authorization")}]}))
        }
    })
    .await;
    let c = oauth_connector("refresh");
    let cache = temp();
    let values = [("client_id", "id"), ("client_secret", "s"), ("refresh_token", "r0")];
    let first = remote(c, &values, &server, &cache);
    assert_eq!(first.rows(&c.tables[0], &first.vars()).await.unwrap()[0]["auth"], json!("Bearer a-r0"));
    // A new server process: the configured r0 was spent, r0x is kept.
    let second = remote(c, &values, &server, &cache);
    assert_eq!(second.rows(&c.tables[0], &second.vars()).await.unwrap()[0]["auth"], json!("Bearer a-r0x"));
    let kept = std::fs::read_dir(&cache).unwrap().next().unwrap().unwrap().path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Another configured token wins over the kept one.
    let other = remote(c, &[("client_id", "id"), ("client_secret", "s"), ("refresh_token", "fresh")], &server, &cache);
    assert_eq!(other.rows(&c.tables[0], &other.vars()).await.unwrap()[0]["auth"], json!("Bearer a-fresh"));
}

#[tokio::test]
async fn a_session_login_gives_the_header_and_the_base() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/login") {
            ok(json!({"session": {"id": "S1"}, "urls": {"base": "https://pod.example.com"}}))
        } else {
            ok(json!({"items": [{"h": r.header("x-session"), "path": r.target}]}))
        }
    })
    .await;
    let c = connector_of(json!({
        "id": "s", "title": "S", "category": "business", "color": "#000000", "mono": "S", "docs": "s",
        "base": "https://unused.example.com",
        "auth": {"kind": "session", "url": "https://login.example.com/login", "form": {"user": "${user}"}, "token": "/session/id", "header": "x-session", "value": "tok ${token}", "base": "/urls/base"},
        "settings": [{"key": "user", "title": "u"}],
        "tables": [{"name": "items", "path": "/api/items", "records": "/items"}]
    }));
    let r = remote(c, &[("user", "me")], &server, &temp());
    let rows = r.rows(&c.tables[0], &r.vars()).await.unwrap();
    assert_eq!(rows[0]["h"], json!("tok S1"));
    assert_eq!(rows[0]["path"], json!("/api/items"));
}

#[test]
fn sigv4_signs_as_aws_documents() {
    // AWS's worked example (IAM ListUsers, 2015-08-30).
    let mut call = Call::get("https://iam.amazonaws.com/");
    call.query = vec![("Action".into(), "ListUsers".into()), ("Version".into(), "2010-05-08".into())];
    call.headers.push(("Content-Type".into(), "application/x-www-form-urlencoded; charset=utf-8".into()));
    let at = chrono::DateTime::parse_from_rfc3339("2015-08-30T12:36:00Z").unwrap().with_timezone(&chrono::Utc);
    auth::sigv4(&mut call, "AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "us-east-1", "iam", None, at).unwrap();
    let header = call.headers.iter().find(|(k, _)| k == "Authorization").unwrap().1.clone();
    assert_eq!(
        header,
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, \
         SignedHeaders=content-type;host;x-amz-date, Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
    );
}

#[test]
fn edgegrid_signs_the_request_line() {
    let mut call = Call::get("https://akab-x.luna.akamaiapis.net/siem/v1/configs/1");
    call.query = vec![("from".into(), "1".into())];
    let at = chrono::DateTime::parse_from_rfc3339("2024-01-02T03:04:05Z").unwrap().with_timezone(&chrono::Utc);
    let a = auth::edgegrid(&call, "ct", "secret", "at", at, "n1").unwrap();
    assert!(a.starts_with("EG1-HMAC-SHA256 client_token=ct;access_token=at;timestamp=20240102T03:04:05+0000;nonce=n1;signature="), "{a}");
    // Signed: another path, another signature; the same request, the same one.
    assert_eq!(a, auth::edgegrid(&call, "ct", "secret", "at", at, "n1").unwrap());
    call.query[0].1 = "2".into();
    assert_ne!(a, auth::edgegrid(&call, "ct", "secret", "at", at, "n1").unwrap());
}

// --- every connector, against a server that answers anything ----------------

fn dummy(c: &Connector, endpoint: &str) -> Vec<(String, String)> {
    c.settings
        .iter()
        .map(|s| {
            let v = match s.key.as_str() {
                "url" | "api_url" => endpoint.to_string(),
                "key" => serde_json::json!({"client_email": "sa@x.iam.gserviceaccount.com", "private_key": TEST_KEY, "token_uri": format!("{endpoint}/token")}).to_string(),
                "repos" => "acme/web,acme/api".to_string(),
                "report_urls" => format!("{endpoint}/ccx/service/customreport2/t/o/R1"),
                "topics" if c.id == "pulsar" => "public/default/t1".to_string(),
                k if k.ends_with('s') && s.default.as_deref().is_some_and(|d| d.contains(',')) => s.default.clone().unwrap(),
                "events_path" => "/v1/audit-events".to_string(),
                _ => s.default.clone().unwrap_or_else(|| format!("v-{}", s.key)),
            };
            (s.key.clone(), v)
        })
        .collect()
}

#[tokio::test]
async fn every_connector_reads_every_table_from_a_server_that_answers_anything() {
    let server = MockServer::start(|r| {
        ok(json!({
            "code": 0, "access_token": "t", "expires_in": 3600, "sessionId": "s", "token": "t", "tokenInfo": {"tokenValue": "t"},
            "nextPageToken": "np", "id": 1, "gid": "g1", "contentUri": "https://api.example.com/content/1", "url": "https://api.example.com/wi/1",
            "path": r.target
        }))
    })
    .await;
    let skip = ["kafka", "amplitude", "pulsar"];
    let mut failures = Vec::new();
    let mut tables = 0;
    for c in catalog().iter().filter(|c| !c.special.as_deref().is_some_and(|s| skip.contains(&s))) {
        let values = dummy(c, &server.endpoint);
        let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut r = remote(c, &pairs, &server, &temp());
        r.config.max_rows = 5;
        let before = server.requests().len();
        if let Err(e) = r.list().await {
            failures.push(format!("{}: list: {e}", c.id));
            continue;
        }
        for f in r.list().await.unwrap() {
            tables += 1;
            if let Err(e) = r.download(&f).await {
                failures.push(format!("{}.{}: {e}", c.id, f.path));
            }
        }
        for q in &server.requests()[before..] {
            if q.target.contains("%24%7B") || q.target.contains("${") || String::from_utf8_lossy(&q.body).contains("${") {
                failures.push(format!("{}: a placeholder was sent: {} {}", c.id, q.target, String::from_utf8_lossy(&q.body)));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(tables > 250, "{tables} tables");
}

#[test]
fn an_amplitude_export_is_unzipped() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(b"{\"event_type\":\"open\",\"user_id\":\"u1\"}\n{\"event_type\":\"close\"}\n").unwrap();
    let packed = gz.finish().unwrap();
    let mut zipped = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut zipped));
        w.start_file("123/123_2024-01-01_0#0.json.gz", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(&packed).unwrap();
        w.finish().unwrap();
    }
    let events = special::amplitude_events(&zipped, 10).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event_type"], json!("open"));
}

#[test]
fn a_message_payload_becomes_columns_or_a_value() {
    assert_eq!(special::payload(br#"{"a":{"b":1}}"#)["a_b"], json!(1));
    assert_eq!(special::payload(b"plain text")["value"], json!("plain text"));
    assert_eq!(special::payload(b"42")["value"], json!(42));
}

// --- the final review's findings -------------------------------------------

#[tokio::test]
async fn a_401_then_a_429_still_logs_in_only_once() {
    let tokens = Arc::new(AtomicUsize::new(0));
    let issued = tokens.clone();
    let slowed = Arc::new(AtomicUsize::new(0));
    let slow = slowed.clone();
    let server = MockServer::start(move |r| {
        if r.target.starts_with("/token") {
            let n = issued.fetch_add(1, Ordering::SeqCst) + 1;
            return ok(json!({"access_token": format!("t{n}"), "expires_in": 3600}));
        }
        if r.header("authorization") == Some("Bearer t1") {
            return MockResponse::json(401, "application/json", json!({"message": "expired"}));
        }
        // The new token meets a busy API twice before it answers.
        if slow.fetch_add(1, Ordering::SeqCst) < 2 {
            return MockResponse::json(429, "application/json", json!({})).with_header("Retry-After", "0");
        }
        ok(json!({"items": [{"id": 1}]}))
    })
    .await;
    let c = oauth_connector("cc");
    let r = remote(c, &[("client_id", "id"), ("client_secret", "s"), ("refresh_token", "")], &server, &temp());
    assert_eq!(r.rows(&c.tables[0], &r.vars()).await.unwrap().len(), 1);
    assert_eq!(tokens.load(Ordering::SeqCst), 2, "one login, then one renewal");
}

#[tokio::test]
async fn a_rotated_refresh_token_survives_a_change_of_another_setting() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/token") {
            let form = String::from_utf8(r.body.clone()).unwrap();
            let used = form.split('&').find_map(|p| p.strip_prefix("refresh_token=")).unwrap_or_default().to_string();
            ok(json!({"access_token": format!("a-{used}"), "refresh_token": format!("{used}x"), "expires_in": 3600}))
        } else {
            ok(json!({"items": [{"auth": r.header("authorization")}]}))
        }
    })
    .await;
    let c = oauth_connector("refresh");
    let cache = temp();
    let values = [("client_id", "id"), ("client_secret", "s"), ("refresh_token", "r0")];
    let first = remote(c, &values, &server, &cache);
    first.rows(&c.tables[0], &first.vars()).await.unwrap();
    // The rows limit changes; r0 is spent, r0x must still be used.
    let mut second = remote(c, &values, &server, &cache);
    second.config.max_rows = 7;
    let second = RestRemote::new(second.config.clone()).with_redirect(&server.endpoint);
    assert_eq!(second.rows(&c.tables[0], &second.vars()).await.unwrap()[0]["auth"], json!("Bearer a-r0x"));
}

#[tokio::test]
async fn a_pubsub_subscription_with_a_dead_letter_policy_is_refused() {
    let server = MockServer::start(|r| {
        if r.target.starts_with("/token") {
            ok(json!({"access_token": "t", "expires_in": 3600}))
        } else if r.target.ends_with(":pull") {
            ok(json!({"receivedMessages": [{"ackId": "a1", "message": {"messageId": "m1", "data": "e30="}}]}))
        } else if r.target.contains(":") {
            ok(json!({}))
        } else {
            ok(json!({"name": "s", "deadLetterPolicy": {"deadLetterTopic": "projects/p/topics/dl", "maxDeliveryAttempts": 5}}))
        }
    })
    .await;
    let c = super::catalog::connector("pubsub").unwrap();
    let values = dummy(c, &server.endpoint);
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = remote(c, &pairs, &server, &temp());
    let files = r.list().await.unwrap();
    let e = r.download(&files[0]).await.unwrap_err().to_string();
    assert!(e.contains("dead-letter"), "{e}");
    assert!(!server.requests().iter().any(|q| q.target.ends_with(":pull")), "nothing was pulled");
}

#[test]
fn an_amplitude_export_stops_reading_at_the_rows_limit() {
    use std::io::Write;
    // Two big files: only the first lines of the first may be read.
    let mut zipped = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut zipped));
        for f in 0..2 {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            for i in 0..50_000 {
                writeln!(gz, "{{\"event_type\":\"e{f}-{i}\"}}").unwrap();
            }
            w.start_file(format!("1/{f}.json.gz"), zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(&gz.finish().unwrap()).unwrap();
        }
        w.finish().unwrap();
    }
    let started = std::time::Instant::now();
    let events = special::amplitude_events(&zipped, 3).unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[2]["event_type"], json!("e0-2"));
    assert!(started.elapsed() < std::time::Duration::from_millis(200), "{:?}", started.elapsed());
}

#[tokio::test]
async fn an_answer_over_the_size_cap_fails_instead_of_filling_memory() {
    let server = MockServer::start(|_| MockResponse { status: 200, headers: vec![], body: vec![b' '; 3 * 1024 * 1024] }).await;
    let c = one_table(json!({"kind": "none"}), json!({}));
    let mut r = remote(c, &[("token", "tk")], &server, &temp());
    r.max_body = 1024 * 1024;
    let e = r.rows(&c.tables[0], &r.vars()).await.unwrap_err().to_string();
    assert!(e.contains("larger than"), "{e}");
}

#[tokio::test]
async fn adobe_report_suites_page_past_the_first_hundred() {
    let server = MockServer::start(|r| {
        let page: u64 = query_of(r).get("page").and_then(|p| p.parse().ok()).unwrap_or(0);
        let n = if page == 0 { 100 } else { 7 };
        if r.target.contains("/token") || r.target.contains("ims") {
            return ok(json!({"access_token": "t", "expires_in": 3600}));
        }
        ok(json!({"content": (0..n).map(|i| json!({"rsid": format!("{page}-{i}")})).collect::<Vec<_>>(), "lastPage": page > 0}))
    })
    .await;
    let c = super::catalog::connector("adobe_analytics").unwrap();
    let values = dummy(c, &server.endpoint);
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut r = remote(c, &pairs, &server, &temp());
    r.config.max_rows = 1000;
    let table = c.tables.iter().find(|t| t.name == "report_suites").unwrap();
    assert_eq!(r.rows(table, &r.vars()).await.unwrap().len(), 107);
}

// --- Binance Web3 -------------------------------------------------------------

#[test]
fn binance_web3_signs_timestamp_method_path_and_body() {
    // The documentation's example request, signed with a made-up secret.
    let mut call = Call::get("https://web3.binance.com/build/api/v1/dex/market/price");
    call.query = vec![("chainId".into(), "1".into()), ("symbol".into(), "ETH USDT".into())];
    let at = chrono::DateTime::parse_from_rfc3339("2026-05-11T10:08:57.715Z").unwrap().with_timezone(&chrono::Utc);
    auth::binance_web3(&mut call, "BX-key", "not-a-real-secret", at).unwrap();
    let header = |name: &str| call.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    assert_eq!(header("X-OC-APIKEY").as_deref(), Some("BX-key"));
    assert_eq!(header("X-OC-TIMESTAMP").as_deref(), Some("2026-05-11T10:08:57.715Z"));
    assert_eq!(header("X-OC-SIGN").as_deref(), Some("c7uVqzQCWM6J9miWgOlk2NutvCfZUfFBIlPR50TfJkU="));
    // The query is sent exactly as it was signed.
    assert!(call.query.is_empty());
    assert!(call.url.ends_with("/build/api/v1/dex/market/price?chainId=1&symbol=ETH%20USDT"), "{}", call.url);
}

#[tokio::test]
async fn an_answer_whose_code_says_failure_is_an_error_even_with_200() {
    let server = MockServer::start(|_| ok(json!({"code": 40001, "msg": "Parameter chains is required", "data": null}))).await;
    let c = super::catalog::connector("binance_web3").unwrap();
    let values = dummy(c, &server.endpoint);
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = remote(c, &pairs, &server, &temp());
    let e = r.rows(&c.tables[0], &r.vars()).await.unwrap_err().to_string();
    assert!(e.contains("40001") && e.contains("Parameter chains is required"), "{e}");
    let sent = &server.requests()[0];
    assert!(sent.header("x-oc-sign").is_some() && sent.header("x-oc-apikey").is_some());
    assert!(sent.target.starts_with("/build/api/v1/dex/"), "{}", sent.target);
}

#[tokio::test]
async fn binance_web3_reads_wallet_transactions_by_cursor_for_each_address() {
    let server = MockServer::start(|r| {
        let q = query_of(r);
        if !r.target.contains("transactions-by-address") {
            return ok(json!({"code": 0, "msg": "success", "data": []}));
        }
        let list = |ids: &[&str], cursor: Option<&str>| json!({"code": 0, "msg": "success", "data": [{"cursor": cursor, "transactionList": ids.iter().map(|i| json!({"txHash": i, "address": q["address"]})).collect::<Vec<_>>()}]});
        match q.get("cursor").map(String::as_str) {
            None => ok(list(&["t1", "t2"], Some("c2"))),
            Some("c2") => ok(list(&["t3"], Some(""))),
            Some(_) => ok(list(&[], None)),
        }
    })
    .await;
    let c = super::catalog::connector("binance_web3").unwrap();
    let mut values = dummy(c, &server.endpoint);
    for (k, v) in values.iter_mut() {
        if k == "addresses" {
            *v = "0xaaa,0xbbb".into();
        }
    }
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = remote(c, &pairs, &server, &temp());
    let table = c.tables.iter().find(|t| t.name == "wallet_transactions").unwrap();
    let files = r.list().await.unwrap();
    assert!(files.iter().any(|f| f.path == "wallet_transactions.ndjson"), "{:?}", files.iter().map(|f| &f.path).collect::<Vec<_>>());
    let rows = r.rows(table, &r.vars()).await.unwrap();
    assert_eq!(rows.len(), 6, "3 per address");
    assert_eq!(rows.iter().filter(|r| r["address"] == json!("0xbbb")).count(), 3);
}

/// Reads every Binance Web3 table from the real API: run with
/// `BINANCE_API_KEY` and `BINANCE_SECRET_KEY` set and `--ignored`.
#[tokio::test]
#[ignore]
async fn binance_web3_live() {
    let (Ok(key), Ok(secret)) = (std::env::var("BINANCE_API_KEY"), std::env::var("BINANCE_SECRET_KEY")) else {
        return;
    };
    let c = super::catalog::connector("binance_web3").unwrap();
    let values: HashMap<String, String> = [
        ("api_key", key.as_str()),
        ("secret_key", secret.as_str()),
        ("chain_id", "1"),
        ("addresses", "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"),
        ("token_address", "0xdac17f958d2ee523a2206206994597c13d831ec7"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let r = RestRemote::new(RestConfig { connector: c, values, max_rows: 300, refresh_minutes: 60, days: 30, cache_root: temp() });
    let files = r.list().await.expect("list (connection check)");
    for f in files {
        let bytes = r.download(&f).await.expect(&f.path);
        let text = String::from_utf8_lossy(&bytes);
        let rows: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let cols: Vec<String> = rows.first().and_then(Value::as_object).map(|o| o.keys().take(6).cloned().collect()).unwrap_or_default();
        println!("LIVE {:<22} {:>5} rows  {:?}", f.path, rows.len(), cols);
    }
}

#[tokio::test]
async fn a_retry_later_code_in_the_body_is_asked_again() {
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let server = MockServer::start(move |_| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            ok(json!({"code": 50000, "msg": "Internal server error, please retry later", "data": null}))
        } else {
            ok(json!({"code": 0, "msg": "success", "data": [{"binanceChainId": "1"}]}))
        }
    })
    .await;
    let c = super::catalog::connector("binance_web3").unwrap();
    let values = dummy(c, &server.endpoint);
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = remote(c, &pairs, &server, &temp());
    assert_eq!(r.rows(&c.tables[0], &r.vars()).await.unwrap().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
