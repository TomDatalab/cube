//! The file engine against a folder of the test and the Excel connector.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::local::{is_internal, LocalConfig, LocalRemote};
use super::*;

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-files-test-{name}-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A workbook of `sheets`, each `[[cells]]` (the first row the header).
fn write_xlsx(path: &Path, sheets: &[(&str, Vec<Vec<&str>>)]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    let mut types = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#);
    let mut book = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#);
    let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (i, (name, rows)) in sheets.iter().enumerate() {
        let n = i + 1;
        types.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#));
        book.push_str(&format!(r#"<sheet name="{name}" sheetId="{n}" r:id="rId{n}"/>"#));
        rels.push_str(&format!(r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
        let mut xml = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#);
        for (r, row) in rows.iter().enumerate() {
            xml.push_str(&format!(r#"<row r="{}">"#, r + 1));
            for (c, cell) in row.iter().enumerate() {
                let col = (b'A' + c as u8) as char;
                let at = format!("{col}{}", r + 1);
                if cell.parse::<f64>().is_ok() {
                    xml.push_str(&format!(r#"<c r="{at}"><v>{cell}</v></c>"#));
                } else {
                    xml.push_str(&format!(r#"<c r="{at}" t="inlineStr"><is><t>{cell}</t></is></c>"#));
                }
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        zip.start_file(format!("xl/worksheets/sheet{n}.xml"), opts).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    types.push_str("</Types>");
    book.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    for (name, body) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_string()),
        ("xl/workbook.xml", book),
        ("xl/_rels/workbook.xml.rels", rels),
    ] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn local_driver(root: &Path, cache: &Path, path: &str, layout: Layout) -> Result<FilesDriver> {
    let env = env(&[
        ("CUBEJS_DB_TYPE", "excel"),
        ("CUBEJS_DB_EXCEL_PATH", path),
        ("CUBEJS_FILES_LOCAL_ROOT", &root.display().to_string()),
        ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
    ]);
    let driver = DriverConfig::from_env_source(&env, None, false)?;
    let remote = LocalRemote::new(LocalConfig::from_env_source(&driver, &env)?)?;
    FilesDriver::new(driver, Arc::new(remote), FilesOptions::from_env("excel", layout, &env)?)
}

async fn count(driver: &FilesDriver, table: &str) -> i64 {
    let r = driver.query(&format!("SELECT count(*) FROM {table}"), &[], &QueryOptions::default()).await.unwrap();
    let v = &r.rows[0][0];
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap()
}

#[test]
fn names_formats_and_paths() {
    assert_eq!(Format::of("a/b.CSV"), Some(Format::Csv));
    assert_eq!(Format::of("a/b.csv.gz"), Some(Format::Csv));
    assert_eq!(Format::of("x.ndjson"), Some(Format::Json));
    assert_eq!(Format::of("x.parquet"), Some(Format::Parquet));
    assert_eq!(Format::of("x.xlsx"), Some(Format::Xlsx));
    assert_eq!(Format::of("x.xls"), None);
    assert_eq!(Format::of("x.parquet.gz"), None);
    assert_eq!(Format::of("readme"), None);
    assert_eq!(table_name("Vendas 2026/Relatório-Final"), "vendas_2026_relatório_final");
    assert_eq!(stem("a/b.csv.gz"), "a/b");
    assert_eq!(stem("a.b/.hidden"), "a.b/.hidden");
    assert_eq!(folder_of("a/b/c.csv"), "a/b");
    assert_eq!(folder_of("c.csv"), "");
    let dir = Path::new("/cache");
    assert_eq!(copy_path(dir, "a/b.csv"), Some(PathBuf::from("/cache/data/a/b.csv")));
    assert_eq!(copy_path(dir, "../x.csv"), None);
    assert_eq!(copy_path(dir, "a//b.csv"), None);
    assert_eq!(relative("/home/u/data/x/y.csv", "/home/u/data"), "x/y.csv");
    assert_eq!(relative("/x.csv", ""), "x.csv");
}

#[test]
fn internal_addresses_are_known() {
    for ip in ["127.0.0.1", "10.1.2.3", "192.168.0.251", "172.16.0.1", "169.254.169.254", "100.64.0.1", "::1", "fd00::1", "fe80::1", "::ffff:127.0.0.1", "0.0.0.0"] {
        assert!(is_internal(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "140.82.112.3", "2606:4700::1111"] {
        assert!(!is_internal(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn reads_the_sheet_names() {
    let dir = scratch("sheets");
    let file = dir.join("book.xlsx");
    write_xlsx(&file, &[("Vendas", vec![vec!["a"], vec!["1"]]), ("R&D", vec![vec!["b"], vec!["2"]])]);
    // `&` is escaped in the XML.
    assert_eq!(xlsx_sheets(&file).unwrap(), ["Vendas", "R&D"]);
    std::fs::write(dir.join("bad.xlsx"), b"not a zip").unwrap();
    assert!(xlsx_sheets(&dir.join("bad.xlsx")).is_err());
}

#[test]
fn plans_a_table_per_file_or_per_folder() {
    let local = |path: &str, format: Format| Local { path: path.into(), file: PathBuf::from(format!("/c/{path}")), format };
    let files = vec![
        local("vendas/jan.csv", Format::Csv),
        local("vendas/fev.csv", Format::Csv),
        local("vendas/notas.json", Format::Json),
        local("estoque.parquet", Format::Parquet),
        local("Vendas/Jan.csv", Format::Csv),
    ];
    let names = |plan: Vec<(String, String)>| plan.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
    assert_eq!(names(plan(&files, Layout::Files)), ["vendas_jan", "vendas_fev", "vendas_notas", "estoque", "vendas_jan_2"]);
    let folders = plan(&files, Layout::Folders);
    assert_eq!(names(folders.clone()), ["root", "vendas", "vendas_2"]);
    // A folder's most common format, its files together by column name
    // (`Vendas/` sorts first and takes `vendas`).
    let vendas = &folders[2].1;
    assert!(vendas.contains("read_csv(['/c/vendas/jan.csv', '/c/vendas/fev.csv'], union_by_name = true)"), "{vendas}");
    assert!(!vendas.contains("notas.json"), "{vendas}");
    assert!(folders[0].1.contains("read_parquet"), "{}", folders[0].1);
}

#[test]
fn a_path_outside_the_files_folder_is_refused() {
    let root = scratch("root");
    let outside = scratch("outside");
    std::fs::write(outside.join("secret.json"), b"{}").unwrap();
    let cache = scratch("cache");
    let err = local_driver(&root, &cache, &outside.join("secret.json").display().to_string(), Layout::Files).unwrap_err().to_string();
    assert!(err.contains("outside the server's files folder"), "{err}");
    // `..` does not climb out either.
    std::fs::create_dir_all(root.join("in")).unwrap();
    let climb = format!("in/../../{}/secret.json", outside.file_name().unwrap().to_string_lossy());
    let err = local_driver(&root, &cache, &climb, Layout::Files).unwrap_err().to_string();
    assert!(err.contains("outside the server's files folder"), "{err}");
}

#[tokio::test]
async fn a_url_to_the_server_itself_is_refused() {
    let root = scratch("root-url");
    let cache = scratch("cache-url");
    let driver = local_driver(&root, &cache, "http://127.0.0.1:8201/?query=SELECT%201&format=.csv", Layout::Files).unwrap();
    let err = driver.test_connection().await.unwrap_err().to_string();
    assert!(err.contains("internal address"), "{err}");
}

#[tokio::test]
async fn reads_csv_and_json_files_as_tables_and_follows_changes() {
    let root = scratch("data");
    let cache = scratch("cache-data");
    std::fs::create_dir_all(root.join("vendas")).unwrap();
    std::fs::write(root.join("vendas/jan.csv"), "id,valor\n1,10\n2,20\n").unwrap();
    std::fs::write(root.join("vendas/fev.csv"), "id,valor,loja\n3,30,A\n").unwrap();
    std::fs::write(root.join("clientes.ndjson"), "{\"id\":1,\"nome\":\"Ana\"}\n{\"id\":2,\"nome\":\"Bia\"}\n").unwrap();
    std::fs::write(root.join("leia-me.txt"), "não é dado").unwrap();

    let driver = local_driver(&root, &cache, ".", Layout::Files).unwrap();
    driver.test_connection().await.unwrap();
    let tree = driver.tables_schema().await.unwrap();
    let tables: Vec<&String> = tree["excel"].keys().collect();
    assert_eq!(tables, ["clientes", "vendas_fev", "vendas_jan"]);
    assert_eq!(count(&driver, "excel.vendas_jan").await, 2);
    assert_eq!(count(&driver, "excel.clientes").await, 2);

    // Folders: the two CSVs of vendas together, by column name.
    let folders = local_driver(&root, &cache, ".", Layout::Folders).unwrap();
    let tree = folders.tables_schema().await.unwrap();
    assert!(tree["excel"].contains_key("vendas"));
    assert_eq!(count(&folders, "excel.vendas").await, 3);
    assert!(tree["excel"]["vendas"].iter().any(|c| c.name == "loja"));

    // A file that changes is read again once listed again; one removed goes.
    std::fs::write(root.join("vendas/jan.csv"), "id,valor\n1,10\n2,20\n9,90\n").unwrap();
    std::fs::remove_file(root.join("clientes.ndjson")).unwrap();
    lock(&LISTINGS).clear();
    let driver = local_driver(&root, &cache, ".", Layout::Files).unwrap();
    let tree = driver.tables_schema().await.unwrap();
    assert!(!tree["excel"].contains_key("clientes"));
    assert_eq!(count(&driver, "excel.vendas_jan").await, 3);
}

#[tokio::test]
async fn reads_each_sheet_of_a_workbook() {
    let root = scratch("xlsx");
    let cache = scratch("cache-xlsx");
    write_xlsx(
        &root.join("Orçamento.xlsx"),
        &[("Receitas", vec![vec!["mes", "valor"], vec!["jan", "100"], vec!["fev", "120"]]), ("Custos", vec![vec!["mes", "valor"], vec!["jan", "80"]])],
    );
    let driver = local_driver(&root, &cache, "Orçamento.xlsx", Layout::Files).unwrap();
    match driver.tables_schema().await {
        Ok(tree) => {
            let tables: Vec<&String> = tree["excel"].keys().collect();
            assert_eq!(tables, ["orçamento_custos", "orçamento_receitas"]);
            assert_eq!(count(&driver, "excel.\"orçamento_receitas\"").await, 2);
        }
        // DuckDB downloads its excel extension the first time: offline, the
        // sheets cannot be read here.
        Err(e) if e.to_string().contains("excel") => eprintln!("skipped, DuckDB's excel extension is not available: {e}"),
        Err(e) => panic!("{e}"),
    }
}

// ---- The cloud remotes, against fakes of their APIs ----

mod cloud {
    use std::sync::Mutex as StdMutex;

    use serde_json::json;

    use super::*;
    use crate::aws_test_server::{MockRequest, MockResponse, MockServer};

    const TEST_KEY: &str = include_str!("../../test/fixtures/rsa_test_key.pem");

    fn ok_json(v: serde_json::Value) -> MockResponse {
        MockResponse::json(200, "application/json", v)
    }

    fn bytes(body: Vec<u8>) -> MockResponse {
        MockResponse { status: 200, headers: vec![("Content-Type".into(), "application/octet-stream".into())], body }
    }

    fn path_of(r: &MockRequest) -> &str {
        r.target.split('?').next().unwrap_or_default()
    }

    fn query_of(r: &MockRequest) -> String {
        let q = r.target.split_once('?').map_or("", |(_, q)| q);
        url::form_urlencoded::parse(q.as_bytes()).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
    }

    async fn tables(driver: &FilesDriver, schema: &str) -> Vec<String> {
        let tree = driver.tables_schema().await.unwrap();
        tree.get(schema).map(|t| t.keys().cloned().collect()).unwrap_or_default()
    }

    fn build(env: &HashMap<String, String>, schema: &'static str, layout: Layout, remote: impl Remote) -> FilesDriver {
        let driver = DriverConfig::from_env_source(env, None, false).unwrap();
        FilesDriver::new(driver, Arc::new(remote), FilesOptions::from_env(schema, layout, env).unwrap()).unwrap()
    }

    #[test]
    fn reads_ids_and_refs_from_urls() {
        use super::super::gdrive::spreadsheet_id;
        use super::super::kaggle::dataset_ref;
        use super::super::msgraph::site_path;
        assert_eq!(spreadsheet_id("https://docs.google.com/spreadsheets/d/1AbC_x/edit#gid=0"), "1AbC_x");
        assert_eq!(spreadsheet_id(" 1AbC "), "1AbC");
        assert_eq!(dataset_ref("https://www.kaggle.com/datasets/zynicide/wine-reviews").as_deref(), Some("zynicide/wine-reviews"));
        assert_eq!(dataset_ref("owner/data.set").as_deref(), Some("owner/data.set"));
        assert_eq!(dataset_ref("only-one"), None);
        assert_eq!(site_path("https://contoso.sharepoint.com/sites/Financas/").unwrap(), ("contoso.sharepoint.com".to_string(), "/sites/Financas".to_string()));
        assert!(site_path("https://example.com/sites/x").is_err());
    }

    #[tokio::test]
    async fn google_drive_walks_a_folder_and_exports_spreadsheets() {
        let book = scratch("gd-book").join("plan.xlsx");
        write_xlsx(&book, &[("Metas", vec![vec!["mes", "meta"], vec!["jan", "5"]])]);
        let xlsx = std::fs::read(&book).unwrap();
        let server = MockServer::start(move |r| {
            let (path, query) = (path_of(r), query_of(r));
            match path {
                "/token" => ok_json(json!({"access_token": "gd-token", "expires_in": 3600})),
                _ if r.header("authorization") != Some("Bearer gd-token") => MockResponse::json(401, "application/json", json!({"error": {"message": "no token"}})),
                "/drive/v3/files" if query.contains("'F1' in parents") => ok_json(json!({"files": [
                    {"id": "S1", "name": "sub", "mimeType": "application/vnd.google-apps.folder"},
                    {"id": "A", "name": "a.csv", "mimeType": "text/csv", "size": "12", "md5Checksum": "m1"},
                    {"id": "P", "name": "Plan", "mimeType": "application/vnd.google-apps.spreadsheet", "modifiedTime": "2026-12-01T00:00:00Z"},
                    {"id": "D", "name": "Doc", "mimeType": "application/vnd.google-apps.document"},
                ]})),
                "/drive/v3/files" if query.contains("'S1' in parents") => ok_json(json!({"files": [
                    {"id": "B", "name": "b.csv", "mimeType": "text/csv", "size": "8", "md5Checksum": "m2"},
                ]})),
                "/drive/v3/files/A" if query.contains("alt=media") => bytes(b"x,y\n1,2\n3,4\n".to_vec()),
                "/drive/v3/files/B" if query.contains("alt=media") => bytes(b"x\n9\n".to_vec()),
                "/drive/v3/files/P/export" => bytes(xlsx.clone()),
                _ => MockResponse::json(404, "application/json", json!({"error": {"message": format!("{path}?{query}")}})),
            }
        })
        .await;
        let credentials = json!({"type": "service_account", "client_email": "cube@p.iam.gserviceaccount.com", "private_key": TEST_KEY, "private_key_id": "k", "token_uri": format!("{}/token", server.endpoint)}).to_string();
        let cache = scratch("gd-cache");
        let env = env(&[
            ("CUBEJS_DB_TYPE", "gdrive"),
            ("CUBEJS_DB_GDRIVE_CREDENTIALS", &credentials),
            ("CUBEJS_DB_GDRIVE_FOLDER_ID", "https://drive.google.com/drive/folders/F1"),
            ("CUBEJS_DB_GOOGLE_DRIVE_API_URL", &server.endpoint),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ]);
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::gdrive::DriveRemote::new(super::super::gdrive::DriveConfig::drive(&cfg, &env).unwrap());
        let files: Vec<String> = remote.list().await.unwrap().into_iter().map(|f| f.path).collect();
        assert_eq!(files, ["a.csv", "Plan.xlsx", "sub/b.csv"]);
        let driver = build(&env, "gdrive", Layout::Files, remote);
        assert_eq!(tables(&driver, "gdrive").await, ["a", "plan_metas", "sub_b"]);
        assert_eq!(count(&driver, "gdrive.a").await, 2);
        assert_eq!(count(&driver, "gdrive.plan_metas").await, 1);
    }

    #[tokio::test]
    async fn onedrive_and_sharepoint_list_through_graph() {
        let token_bodies = Arc::new(StdMutex::new(Vec::new()));
        let seen = token_bodies.clone();
        let server = MockServer::start(move |r| {
            let path = path_of(r).to_string();
            if path == "/t1/oauth2/v2.0/token" {
                seen.lock().unwrap().push(String::from_utf8_lossy(&r.body).to_string());
                return ok_json(json!({"access_token": "ms-token", "expires_in": 3600}));
            }
            if r.header("authorization") != Some("Bearer ms-token") {
                return MockResponse::json(401, "application/json", json!({"error": {"message": "InvalidAuthenticationToken"}}));
            }
            match path.as_str() {
                "/v1.0/users/ana%40contoso.com/drive/root:/Relatorios:/children" => ok_json(json!({"value": [
                    {"id": "f1", "name": "2026", "folder": {"childCount": 1}},
                    {"id": "x1", "name": "resumo.csv", "size": 9, "eTag": "e1", "file": {}},
                ]})),
                "/v1.0/users/ana%40contoso.com/drive/items/f1/children" => ok_json(json!({"value": [
                    {"id": "x2", "name": "dez.csv", "size": 9, "eTag": "e2", "file": {}},
                ]})),
                "/v1.0/users/ana%40contoso.com/drive/items/x1/content" | "/v1.0/users/ana%40contoso.com/drive/items/x2/content" => bytes(b"a,b\n1,2\n".to_vec()),
                "/v1.0/sites/contoso.sharepoint.com:/sites/Financas" => ok_json(json!({"id": "site-1"})),
                "/v1.0/sites/site-1/drives" => ok_json(json!({"value": [{"id": "lib-0", "name": "Arquivo"}, {"id": "lib-1", "name": "Documents"}]})),
                "/v1.0/drives/lib-1/root/children" => ok_json(json!({"value": [{"id": "y1", "name": "orcamento.csv", "size": 9, "eTag": "e3", "file": {}}]})),
                "/v1.0/drives/lib-1/items/y1/content" => bytes(b"c,d\n5,6\n".to_vec()),
                other => MockResponse::json(404, "application/json", json!({"error": {"message": other}})),
            }
        })
        .await;
        let graph = format!("{}/v1.0", server.endpoint);
        let cache = scratch("ms-cache");
        let common = [
            ("CUBEJS_DB_MS_TENANT_ID", "t1"),
            ("CUBEJS_DB_MS_CLIENT_ID", "app"),
            ("CUBEJS_DB_MS_CLIENT_SECRET", "s3cr3t"),
            ("CUBEJS_DB_MS_GRAPH_URL", graph.as_str()),
            ("CUBEJS_DB_MS_LOGIN_URL", server.endpoint.as_str()),
        ];
        let cache_dir = cache.display().to_string();
        let mut od: Vec<(&str, &str)> = common.to_vec();
        od.extend([("CUBEJS_DB_TYPE", "onedrivefolders"), ("CUBEJS_DB_ONEDRIVE_USER", "ana@contoso.com"), ("CUBEJS_DB_MS_PATH", "/Relatorios/"), ("CUBEJS_API_CACHE_DIR", cache_dir.as_str())]);
        let env_od = env(&od);
        let cfg = DriverConfig::from_env_source(&env_od, None, false).unwrap();
        let remote = super::super::msgraph::GraphRemote::new(super::super::msgraph::GraphConfig::onedrive(&cfg, &env_od).unwrap());
        let driver = build(&env_od, "onedrive", Layout::Folders, remote);
        assert_eq!(tables(&driver, "onedrive").await, ["2026", "root"]);
        assert!(token_bodies.lock().unwrap()[0].contains("scope=https%3A%2F%2Fgraph.microsoft.com%2F.default"));
        assert!(token_bodies.lock().unwrap()[0].contains("grant_type=client_credentials"));

        let mut sp: Vec<(&str, &str)> = common.to_vec();
        sp.extend([("CUBEJS_DB_TYPE", "sharepoint"), ("CUBEJS_DB_SHAREPOINT_SITE_URL", "https://contoso.sharepoint.com/sites/Financas"), ("CUBEJS_API_CACHE_DIR", cache_dir.as_str())]);
        let env_sp = env(&sp);
        let cfg = DriverConfig::from_env_source(&env_sp, None, false).unwrap();
        let remote = super::super::msgraph::GraphRemote::new(super::super::msgraph::GraphConfig::sharepoint(&cfg, &env_sp).unwrap());
        let driver = build(&env_sp, "sharepoint", Layout::Files, remote);
        // The "Documents" library, not the site's first.
        assert_eq!(tables(&driver, "sharepoint").await, ["orcamento"]);
        assert_eq!(count(&driver, "sharepoint.orcamento").await, 1);
    }

    #[tokio::test]
    async fn hugging_face_makes_a_table_of_each_config_and_split() {
        // Two shards of the train split, one of test, as Parquet.
        let dir = scratch("hf-parquet");
        let duck = DuckDbDriver::new(DuckDbConfig::default()).unwrap();
        for (file, rows) in [("train-0.parquet", "1, 2"), ("train-1.parquet", "3"), ("test-0.parquet", "4")] {
            let path = dir.join(file).display().to_string();
            let values = rows.split(", ").map(|r| format!("({r})")).collect::<Vec<_>>().join(", ");
            duck.query(&format!("COPY (SELECT * FROM (VALUES {values}) AS t(label)) TO '{path}' (FORMAT parquet)"), &[], &QueryOptions::default()).await.unwrap();
        }
        let read = |f: &str| std::fs::read(dir.join(f)).unwrap();
        let shards: HashMap<String, Vec<u8>> = ["train-0.parquet", "train-1.parquet", "test-0.parquet"].iter().map(|f| (format!("/files/{f}"), read(f))).collect();
        let server = MockServer::start(move |r| {
            if r.header("authorization") != Some("Bearer hf_x") {
                return MockResponse::json(401, "application/json", json!({"error": "Unauthorized"}));
            }
            if path_of(r) == "/parquet" {
                assert!(query_of(r).contains("dataset=stanfordnlp/imdb"), "{}", r.target);
                let host = r.header("host").unwrap_or_default().to_string();
                let file = |split: &str, name: &str| json!({"dataset": "stanfordnlp/imdb", "config": "plain_text", "split": split, "url": format!("http://{host}/files/{name}"), "filename": name, "size": 300});
                return ok_json(json!({"parquet_files": [file("train", "train-0.parquet"), file("train", "train-1.parquet"), file("test", "test-0.parquet")]}));
            }
            match shards.get(path_of(r)) {
                Some(b) => bytes(b.clone()),
                None => MockResponse::json(404, "application/json", json!({"error": "not found"})),
            }
        })
        .await;
        let cache = scratch("hf-cache");
        let env = env(&[
            ("CUBEJS_DB_TYPE", "huggingface"),
            ("CUBEJS_DB_HF_DATASETS", "https://huggingface.co/datasets/stanfordnlp/imdb"),
            ("CUBEJS_DB_HF_TOKEN", "hf_x"),
            ("CUBEJS_DB_HF_API_URL", &server.endpoint),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ]);
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::huggingface::HfRemote::new(super::super::huggingface::HfConfig::from_env_source(&cfg, &env).unwrap());
        let driver = build(&env, "huggingface", Layout::Folders, remote);
        assert_eq!(tables(&driver, "huggingface").await, ["imdb_plain_text_test", "imdb_plain_text_train"]);
        assert_eq!(count(&driver, "huggingface.imdb_plain_text_train").await, 3);
    }

    #[test]
    fn netsuite_signs_as_oauth_1_does() {
        use super::super::netsuite::{encode, oauth_header, NetSuiteConfig};
        let config = NetSuiteConfig {
            account: "1234567_SB1".into(),
            consumer_key: "ck".into(),
            consumer_secret: "cs".into(),
            token_id: "tk".into(),
            token_secret: "ts".into(),
            tables: vec!["customer".into()],
            max_rows: 10,
            refresh_minutes: 60,
            api_url: "https://1234567-sb1.suitetalk.api.netsuite.com".into(),
        };
        let url = "https://1234567-sb1.suitetalk.api.netsuite.com/services/rest/query/v1/suiteql";
        let header = oauth_header(&config, "POST", url, &[("limit", "1000".into()), ("offset", "0".into())], 1_700_000_000, "n1").unwrap();
        assert!(header.starts_with("OAuth realm=\"1234567_SB1\", oauth_consumer_key=\"ck\""), "{header}");
        // Python's hmac over the same base string.
        assert!(header.ends_with(&format!("oauth_signature=\"{}\"", encode("S8leuLysRbEnIMSlNK/1sdITNLqz21OKgWL3t45TSEc="))), "{header}");
        assert_eq!(encode("a b/c~"), "a%20b%2Fc~");
    }

    #[test]
    fn odata_rows_are_flattened() {
        use super::super::odata::{entity_sets_of, flat_row, page_of};
        let row = json!({"__metadata": {"uri": "x"}, "SalesOrder": "1", "Net": "10.5", "CreationDate": "/Date(1700000000000)/", "to_Item": {"__deferred": {}}, "Qty": 3});
        assert_eq!(flat_row(&row), json!({"SalesOrder": "1", "Net": "10.5", "CreationDate": "2023-11-14T22:13:20.000", "Qty": 3}));
        let (rows, next) = page_of(&json!({"d": {"results": [{"a": 1}], "__next": "A_X?$skiptoken=2"}}));
        assert_eq!((rows.len(), next.as_deref()), (1, Some("A_X?$skiptoken=2")));
        let (rows, next) = page_of(&json!({"value": [{"a": 1}, {"a": 2}], "@odata.nextLink": "https://h/x?$skip=2"}));
        assert_eq!((rows.len(), next.as_deref()), (2, Some("https://h/x?$skip=2")));
        assert_eq!(entity_sets_of(&json!({"d": {"EntitySets": ["A", "B"]}})), ["A", "B"]);
        assert_eq!(entity_sets_of(&json!({"value": [{"name": "A", "kind": "EntitySet"}, {"name": "F", "kind": "FunctionImport"}]})), ["A"]);
    }

    #[tokio::test]
    async fn sap_reads_entity_sets_page_by_page() {
        let server = MockServer::start(|r| {
            if r.header("authorization") != Some("Basic dTpw") {
                return MockResponse::json(401, "application/json", json!({"error": {"message": {"value": "Logon failed"}}}));
            }
            let q = query_of(r);
            assert!(q.contains("sap-client=100"), "{}", r.target);
            match path_of(r) {
                "/sap/opu/odata/sap/Z_ODP_SRV/" => ok_json(json!({"d": {"EntitySets": ["FactsOf0FI_GL_14", "AttrOf0MATERIAL", "SomethingElse"]}})),
                "/sap/opu/odata/sap/Z_ODP_SRV/FactsOf0FI_GL_14" if !q.contains("$skiptoken") => ok_json(json!({"d": {"results": [
                    {"__metadata": {}, "BELNR": "1", "DMBTR": "10.00", "BUDAT": "/Date(1700000000000)/"},
                ], "__next": "FactsOf0FI_GL_14?$skiptoken=1"}})),
                "/sap/opu/odata/sap/Z_ODP_SRV/FactsOf0FI_GL_14" => ok_json(json!({"d": {"results": [{"BELNR": "2", "DMBTR": "5.00"}]}})),
                "/sap/opu/odata/sap/Z_ODP_SRV/AttrOf0MATERIAL" => ok_json(json!({"d": {"results": [{"MATNR": "M1"}]}})),
                other => MockResponse::json(404, "application/json", json!({"error": {"message": {"value": other}}})),
            }
        })
        .await;
        let cache = scratch("sap-cache");
        let url = format!("{}/sap/opu/odata/sap/Z_ODP_SRV", server.endpoint);
        let env = env(&[
            ("CUBEJS_DB_TYPE", "sap_extractors"),
            ("CUBEJS_DB_SAP_URL", &url),
            ("CUBEJS_DB_USER", "u"),
            ("CUBEJS_DB_PASS", "p"),
            ("CUBEJS_DB_SAP_CLIENT", "100"),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ]);
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::odata::ODataRemote::new(super::super::odata::ODataConfig::from_env_source(&cfg, &env, super::super::odata::Kind::Extractors).unwrap());
        let driver = build(&env, "sap_extractors", Layout::Files, remote);
        // Only the extractor sets.
        assert_eq!(tables(&driver, "sap_extractors").await, ["attrof0material", "factsof0fi_gl_14"]);
        assert_eq!(count(&driver, "sap_extractors.factsof0fi_gl_14").await, 2);
    }

    #[tokio::test]
    async fn oracle_erp_and_netsuite_page_until_no_more() {
        let server = MockServer::start(|r| {
            let q = query_of(r);
            let offset: usize = q.split('&').find_map(|p| p.strip_prefix("offset=")).and_then(|v| v.parse().ok()).unwrap_or(0);
            match path_of(r) {
                "/fscmRestApi/resources/latest/invoices" => {
                    if r.header("authorization") != Some("Basic dTpw") {
                        return MockResponse::json(401, "application/json", json!({"title": "Unauthorized"}));
                    }
                    let items: Vec<_> = (offset..(offset + 2).min(3)).map(|i| json!({"InvoiceId": i, "InvoiceAmount": 10 * i, "links": []})).collect();
                    ok_json(json!({"items": items, "hasMore": offset + 2 < 3}))
                }
                "/services/rest/query/v1/suiteql" => {
                    let auth = r.header("authorization").unwrap_or_default();
                    if !auth.starts_with("OAuth realm=\"TSTDRV1\"") || r.header("prefer") != Some("transient") {
                        return MockResponse::json(401, "application/json", json!({"title": "Unauthorized"}));
                    }
                    assert_eq!(r.json()["q"], "SELECT * FROM customer");
                    let items: Vec<_> = (offset..(offset + 1).min(2)).map(|i| json!({"id": i.to_string(), "companyname": "ACME", "links": [{"rel": "self"}]})).collect();
                    ok_json(json!({"items": items, "hasMore": offset + 1 < 2}))
                }
                other => MockResponse::json(404, "application/json", json!({"title": other})),
            }
        })
        .await;
        let cache = scratch("erp-cache");
        let cache_dir = cache.display().to_string();
        let env_o = env(&[
            ("CUBEJS_DB_TYPE", "oracle_erp"),
            ("CUBEJS_DB_ORACLE_ERP_URL", &server.endpoint),
            ("CUBEJS_DB_USER", "u"),
            ("CUBEJS_DB_PASS", "p"),
            ("CUBEJS_DB_ORACLE_ERP_RESOURCES", "invoices"),
            ("CUBEJS_API_CACHE_DIR", &cache_dir),
        ]);
        let cfg = DriverConfig::from_env_source(&env_o, None, false).unwrap();
        let remote = super::super::oracle_erp::OracleErpRemote::new(super::super::oracle_erp::OracleErpConfig::from_env_source(&cfg, &env_o).unwrap());
        let driver = build(&env_o, "oracle_erp", Layout::Files, remote);
        assert_eq!(tables(&driver, "oracle_erp").await, ["invoices"]);
        assert_eq!(count(&driver, "oracle_erp.invoices").await, 3);

        let env_n = env(&[
            ("CUBEJS_DB_TYPE", "netsuite"),
            ("CUBEJS_DB_NETSUITE_ACCOUNT", "tstdrv1"),
            ("CUBEJS_DB_NETSUITE_CONSUMER_KEY", "ck"),
            ("CUBEJS_DB_NETSUITE_CONSUMER_SECRET", "cs"),
            ("CUBEJS_DB_NETSUITE_TOKEN_ID", "tk"),
            ("CUBEJS_DB_NETSUITE_TOKEN_SECRET", "ts"),
            ("CUBEJS_DB_NETSUITE_TABLES", "customer"),
            ("CUBEJS_DB_NETSUITE_API_URL", &server.endpoint),
            ("CUBEJS_API_CACHE_DIR", &cache_dir),
        ]);
        let cfg = DriverConfig::from_env_source(&env_n, None, false).unwrap();
        let remote = super::super::netsuite::NetSuiteRemote::new(super::super::netsuite::NetSuiteConfig::from_env_source(&cfg, &env_n).unwrap());
        let driver = build(&env_n, "netsuite", Layout::Files, remote);
        assert_eq!(tables(&driver, "netsuite").await, ["customer"]);
        assert_eq!(count(&driver, "netsuite.customer").await, 2);
    }

    #[test]
    fn salesforce_settings_are_checked() {
        use super::super::salesforce::{error_text, fields_of, SalesforceConfig};
        let base = [
            ("CUBEJS_DB_TYPE", "salesforce"),
            ("CUBEJS_DB_SALESFORCE_URL", "https://acme.my.salesforce.com/"),
            ("CUBEJS_DB_SALESFORCE_CLIENT_ID", "id"),
            ("CUBEJS_DB_SALESFORCE_CLIENT_SECRET", "secret"),
            ("CUBEJS_DB_SALESFORCE_OBJECTS", " Account, Invoice__c ,"),
        ];
        let config_of = |extra: &[(&str, &str)]| {
            let mut pairs: Vec<(&str, &str)> = base.to_vec();
            pairs.retain(|(k, _)| !extra.iter().any(|(e, _)| e == k));
            pairs.extend_from_slice(extra);
            let env = env(&pairs);
            let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
            SalesforceConfig::from_env_source(&cfg, &env)
        };
        let c = config_of(&[]).unwrap();
        assert_eq!(c.url, "https://acme.my.salesforce.com");
        assert_eq!(c.objects, ["Account", "Invoice__c"]);
        assert_eq!((c.max_rows, c.refresh_minutes, c.api_version.as_str()), (100_000, 60, "v62.0"));
        assert!(!format!("{c:?}").contains("secret"));
        assert_eq!(config_of(&[("CUBEJS_DB_SALESFORCE_API_VERSION", "61.0")]).unwrap().api_version, "v61.0");
        assert!(config_of(&[("CUBEJS_DB_SALESFORCE_API_VERSION", "v6x")]).is_err());
        assert!(config_of(&[("CUBEJS_DB_SALESFORCE_OBJECTS", "Account;DROP")]).unwrap_err().to_string().contains("Account;DROP"));
        assert!(config_of(&[("CUBEJS_DB_SALESFORCE_URL", "acme.my.salesforce.com")]).is_err());
        assert!(config_of(&[("CUBEJS_DB_SALESFORCE_CLIENT_SECRET", "")]).unwrap_err().to_string().contains("CLIENT_SECRET"));
        assert!(config_of(&[("CUBEJS_DB_SALESFORCE_MAX_ROWS", "0")]).is_err());

        let describe = json!({"fields": [
            {"name": "Id", "type": "id"}, {"name": "BillingAddress", "type": "address"},
            {"name": "BillingCity", "type": "string"}, {"name": "Geo__c", "type": "location"},
        ]});
        assert_eq!(fields_of(&describe), ["Id", "BillingCity"]);
        assert_eq!(error_text(r#"[{"message":"sObject type 'Foo' is not supported.","errorCode":"INVALID_TYPE"}]"#), "sObject type 'Foo' is not supported.");
        assert_eq!(error_text(r#"{"error":"invalid_client","error_description":"invalid client credentials"}"#), "invalid client credentials");
    }

    #[tokio::test]
    async fn salesforce_logs_in_describes_and_pages() {
        let logins = Arc::new(AtomicUsize::new(0));
        let seen = logins.clone();
        let server = MockServer::start(move |r| {
            match path_of(r) {
                "/services/oauth2/token" => {
                    let body = String::from_utf8_lossy(&r.body).to_string();
                    if !body.contains("grant_type=client_credentials") || !body.contains("client_id=ck") || !body.contains("client_secret=cs") {
                        return MockResponse::json(400, "application/json", json!({"error": "invalid_client", "error_description": "invalid client credentials"}));
                    }
                    // The first token is already expired: the connector logs in again.
                    let n = seen.fetch_add(1, Ordering::SeqCst);
                    ok_json(json!({"access_token": format!("tok{n}"), "instance_url": "", "token_type": "Bearer"}))
                }
                _ if !r.header("authorization").is_some_and(|a| a.starts_with("Bearer tok") && a != "Bearer tok0") => {
                    MockResponse::json(401, "application/json", json!([{"message": "Session expired or invalid", "errorCode": "INVALID_SESSION_ID"}]))
                }
                "/services/data/v62.0/sobjects/Account/describe" => ok_json(json!({"fields": [
                    {"name": "Id", "type": "id"}, {"name": "Name", "type": "string"},
                    {"name": "BillingAddress", "type": "address"}, {"name": "AnnualRevenue", "type": "currency"},
                ]})),
                "/services/data/v62.0/query" => {
                    assert_eq!(query_of(r), "q=SELECT Id,Name,AnnualRevenue FROM Account LIMIT 100000");
                    ok_json(json!({"totalSize": 3, "done": false, "nextRecordsUrl": "/services/data/v62.0/query/01g-2000", "records": [
                        {"attributes": {"type": "Account"}, "Id": "001A", "Name": "ACME", "AnnualRevenue": 10.5},
                        {"attributes": {"type": "Account"}, "Id": "001B", "Name": "Globex", "AnnualRevenue": null},
                    ]}))
                }
                "/services/data/v62.0/query/01g-2000" => ok_json(json!({"totalSize": 3, "done": true, "records": [
                    {"attributes": {"type": "Account"}, "Id": "001C", "Name": "Initech", "AnnualRevenue": 7},
                ]})),
                "/services/data/v62.0/sobjects/Nope__c/describe" => {
                    MockResponse::json(404, "application/json", json!([{"message": "The requested resource does not exist", "errorCode": "NOT_FOUND"}]))
                }
                other => MockResponse::json(404, "application/json", json!([{"message": other}])),
            }
        })
        .await;
        let cache = scratch("sf-cache");
        let cache_dir = cache.display().to_string();
        let settings = |objects: &'static str, secret: &'static str| {
            env(&[
                ("CUBEJS_DB_TYPE", "salesforce"),
                ("CUBEJS_DB_SALESFORCE_URL", &server.endpoint),
                ("CUBEJS_DB_SALESFORCE_CLIENT_ID", "ck"),
                ("CUBEJS_DB_SALESFORCE_CLIENT_SECRET", secret),
                ("CUBEJS_DB_SALESFORCE_OBJECTS", objects),
                ("CUBEJS_API_CACHE_DIR", &cache_dir),
            ])
        };
        let remote_of = |env: &HashMap<String, String>| {
            let cfg = DriverConfig::from_env_source(env, None, false).unwrap();
            super::super::salesforce::SalesforceRemote::new(super::super::salesforce::SalesforceConfig::from_env_source(&cfg, env).unwrap())
        };
        let env_ok = settings("Account", "cs");
        let driver = build(&env_ok, "salesforce", Layout::Files, remote_of(&env_ok));
        assert_eq!(tables(&driver, "salesforce").await, ["account"]);
        assert_eq!(count(&driver, "salesforce.account").await, 3);
        assert_eq!(logins.load(Ordering::SeqCst), 2);
        let names = driver.query("SELECT Name FROM salesforce.account ORDER BY Id", &[], &QueryOptions::default()).await.unwrap();
        assert_eq!(names.rows.iter().map(|r| r[0].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>(), ["ACME", "Globex", "Initech"]);

        let env_bad = settings("Account", "wrong");
        let err = remote_of(&env_bad).list().await.unwrap_err().to_string();
        assert!(err.contains("invalid client credentials"), "{err}");

        let env_missing = settings("Nope__c", "cs");
        let remote = remote_of(&env_missing);
        let files = remote.list().await.unwrap();
        let err = remote.download(&files[0]).await.unwrap_err().to_string();
        assert!(err.contains("Nope__c") && err.contains("does not exist"), "{err}");
    }

    #[tokio::test]
    async fn kaggle_lists_a_dataset_and_unzips_a_file() {
        let zipped = {
            let mut buf = std::io::Cursor::new(Vec::new());
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("wine.csv", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"pais,nota\nBR,90\nPT,88\n").unwrap();
            z.finish().unwrap();
            buf.into_inner()
        };
        let server = MockServer::start(move |r| {
            if r.header("authorization") != Some("Basic dTprZXk=") {
                return MockResponse::json(401, "application/json", json!({"message": "Unauthenticated"}));
            }
            match path_of(r) {
                "/datasets/list/owner/wine-reviews" => ok_json(json!({"datasetFiles": [
                    {"name": "wine.csv", "totalBytes": 30, "creationDate": "2026-01-01"},
                    {"name": "readme.md", "totalBytes": 3},
                ]})),
                "/datasets/download/owner/wine-reviews/wine.csv" => bytes(zipped.clone()),
                other => MockResponse::json(404, "application/json", json!({"message": other})),
            }
        })
        .await;
        let cache = scratch("kg-cache");
        let env = env(&[
            ("CUBEJS_DB_TYPE", "kaggle"),
            ("CUBEJS_DB_KAGGLE_USERNAME", "u"),
            ("CUBEJS_DB_KAGGLE_KEY", "key"),
            ("CUBEJS_DB_KAGGLE_DATASETS", "https://www.kaggle.com/datasets/owner/wine-reviews"),
            ("CUBEJS_DB_KAGGLE_API_URL", &server.endpoint),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ]);
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::kaggle::KaggleRemote::new(super::super::kaggle::KaggleConfig::from_env_source(&cfg, &env).unwrap());
        let driver = build(&env, "kaggle", Layout::Files, remote);
        assert_eq!(tables(&driver, "kaggle").await, ["wine_reviews_wine"]);
        assert_eq!(count(&driver, "kaggle.wine_reviews_wine").await, 2);
    }

    const GEM_USE: &str = "I'm need using this data to apply in one open source academic project, the main objective is monitoring oil instalations";

    fn gem_env(endpoint: &str, cache: &std::path::Path, use_case: &str) -> HashMap<String, String> {
        env(&[
            ("CUBEJS_DB_TYPE", "gem"),
            ("CUBEJS_DB_GEM_NAME", "Ada Lovelace"),
            ("CUBEJS_DB_GEM_EMAIL", "ada@example.org"),
            ("CUBEJS_DB_GEM_ORGANIZATION", "example"),
            ("CUBEJS_DB_GEM_SECTOR", "Academic/Research"),
            ("CUBEJS_DB_GEM_COUNTRY", "United States"),
            ("CUBEJS_DB_GEM_USE_CASE", use_case),
            ("CUBEJS_DB_GEM_API_URL", endpoint),
            ("CUBEJS_DB_GEM_KEY", "pub-key"),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ])
    }

    #[tokio::test]
    async fn gem_fills_in_the_download_form_once_and_reads_the_tracker_workbook() {
        let book = scratch("gem-book").join("goget.xlsx");
        write_xlsx(&book, &[
            ("About", vec![vec!["note"], vec!["CC BY 4.0"]]),
            ("Field-level main data", vec![vec!["Unit ID", "Latitude", "Longitude"], vec!["F1", "-22.5", "-40.1"], vec!["F2", "-23.0", "-41.2"]]),
        ]);
        let xlsx = std::fs::read(&book).unwrap();
        let forms = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
        let seen = forms.clone();
        let server = MockServer::start(move |r| {
            let endpoint = format!("http://{}", r.header("host").unwrap_or_default());
            match (r.method.as_str(), path_of(r)) {
                ("POST", "/rest/v1/rpc/mint_submission") => {
                    if r.header("apikey") != Some("pub-key") {
                        return MockResponse::json(401, "application/json", json!({"message": "no key"}));
                    }
                    seen.lock().unwrap().push(serde_json::from_slice(&r.body).unwrap());
                    ok_json(json!({"mode": "slugs", "submission_id": "s1", "capability_token": "cap"}))
                }
                ("POST", "/functions/v1/presign") if r.header("authorization") == Some("Bearer cap") => ok_json(json!({"urls": [
                    {"slug": "oil-gas-extraction-tracker", "filename": "Global-Oil-and-Gas-Extraction-Tracker-March-2026.xlsx", "url": format!("{endpoint}/files/goget.xlsx?sig=1")},
                ]})),
                ("GET", "/files/goget.xlsx") => bytes(xlsx.clone()),
                (_, other) => MockResponse::json(404, "application/json", json!({"message": other})),
            }
        })
        .await;
        let cache = scratch("gem-cache");
        let env = gem_env(&server.endpoint, &cache, GEM_USE);
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::gem::GemRemote::new(super::super::gem::GemConfig::from_env_source(&cfg, &env).unwrap());
        let driver = build(&env, "gem", Layout::Files, remote);
        // Named by the tracker, not by its release, so a model outlives the next release.
        assert_eq!(tables(&driver, "gem").await, ["oil_gas_extraction_tracker_about", "oil_gas_extraction_tracker_field_level_main_data"]);
        assert_eq!(count(&driver, "gem.oil_gas_extraction_tracker_field_level_main_data").await, 2);

        // Another driver of the same connection lists from what the form gave.
        let again = super::super::gem::GemRemote::new(super::super::gem::GemConfig::from_env_source(&cfg, &env).unwrap());
        assert_eq!(again.list().await.unwrap()[0].modified.as_deref(), Some("Global-Oil-and-Gas-Extraction-Tracker-March-2026.xlsx"));

        let forms = forms.lock().unwrap();
        assert_eq!(forms.len(), 1, "the form is sent once");
        let form = &forms[0];
        assert_eq!(form["name"], "Ada Lovelace");
        assert_eq!(form["email"], "ada@example.org");
        assert_eq!(form["organization"], "example");
        assert_eq!(form["sector"], "Academic / Research");
        assert_eq!(form["country"], "United States");
        assert_eq!(form["use_case"], GEM_USE);
        assert_eq!(form["email_optin"], true);
        assert_eq!(form["custom_fields"], json!({"inside_gas": "on"}));
        assert_eq!(form["requested_slugs"], json!(["oil-gas-extraction-tracker"]));
        assert_eq!(form["request_mode"], "slugs");
        assert!(form["license_text"].as_str().unwrap().contains("CC BY 4.0"));
    }

    #[test]
    fn gem_wants_the_whole_form() {
        let cache = scratch("gem-cfg");
        let short = gem_env("http://x", &cache, "monitoring");
        let cfg = DriverConfig::from_env_source(&short, None, false).unwrap();
        let err = super::super::gem::GemConfig::from_env_source(&cfg, &short).unwrap_err().to_string();
        assert!(err.contains("100"), "{err}");
        let mut odd = gem_env("http://x", &cache, GEM_USE);
        odd.insert("CUBEJS_DB_GEM_SECTOR".into(), "Astrology".into());
        let cfg = DriverConfig::from_env_source(&odd, None, false).unwrap();
        let err = super::super::gem::GemConfig::from_env_source(&cfg, &odd).unwrap_err().to_string();
        assert!(err.contains("Academic / Research"), "{err}");
        let mut no_mail = gem_env("http://x", &cache, GEM_USE);
        no_mail.remove("CUBEJS_DB_GEM_EMAIL");
        let cfg = DriverConfig::from_env_source(&no_mail, None, false).unwrap();
        assert!(super::super::gem::GemConfig::from_env_source(&cfg, &no_mail).is_err());
    }
}

/// Against real servers (`cargo test -- --ignored live_`): an FTP server at
/// `CUBE_TEST_FTP` (`host:port`) and an SFTP one at `CUBE_TEST_SFTP`, both
/// with the user `tester`/`tpass` and a folder `dados` holding
/// `vendas/jan.csv`, `vendas/fev.csv` and `clientes.ndjson`.
mod live {
    use super::*;

    fn live_env(kind: &str, var: &str, cache: &Path) -> Option<HashMap<String, String>> {
        let at = std::env::var(var).ok()?;
        let (host, port) = at.split_once(':')?;
        Some(env(&[
            ("CUBEJS_DB_TYPE", kind),
            ("CUBEJS_DB_HOST", host),
            ("CUBEJS_DB_PORT", port),
            ("CUBEJS_DB_USER", "tester"),
            ("CUBEJS_DB_PASS", "tpass"),
            ("CUBEJS_DB_NAME", "dados"),
            ("CUBEJS_API_CACHE_DIR", &cache.display().to_string()),
        ]))
    }

    async fn check(driver: FilesDriver, schema: &str) {
        driver.test_connection().await.unwrap();
        let tree = driver.tables_schema().await.unwrap();
        let mut tables: Vec<&String> = tree[schema].keys().collect();
        tables.sort();
        assert_eq!(tables, ["clientes", "vendas_fev", "vendas_jan"]);
        assert_eq!(count(&driver, &format!("{schema}.vendas_jan")).await, 2);
    }

    #[cfg(feature = "ftp")]
    #[tokio::test]
    #[ignore]
    async fn live_ftp() {
        let cache = scratch("live-ftp");
        let Some(env) = live_env("ftp", "CUBE_TEST_FTP", &cache) else { return };
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::ftp::FtpRemote::new(super::super::ftp::FtpConfig::from_env_source(&cfg, &env).unwrap());
        let driver = FilesDriver::new(cfg, Arc::new(remote), FilesOptions::from_env("ftp", Layout::Files, &env).unwrap()).unwrap();
        check(driver, "ftp").await;
    }

    #[cfg(feature = "sftp")]
    #[tokio::test]
    #[ignore]
    async fn live_sftp() {
        let cache = scratch("live-sftp");
        let Some(env) = live_env("sftp", "CUBE_TEST_SFTP", &cache) else { return };
        let cfg = DriverConfig::from_env_source(&env, None, false).unwrap();
        let remote = super::super::sftp::SftpRemote::new(super::super::sftp::SftpConfig::from_env_source(&cfg, &env).unwrap());
        let driver = FilesDriver::new(cfg, Arc::new(remote), FilesOptions::from_env("sftp", Layout::Files, &env).unwrap()).unwrap();
        check(driver, "sftp").await;
    }
}
