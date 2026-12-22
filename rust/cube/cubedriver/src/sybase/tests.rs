use std::collections::HashMap;

use serde_json::json;

use super::tds::{decode, language, login_record, packets, parse, ColumnFormat};
use super::*;

fn col(type_id: u8, size: u32, scale: u8) -> ColumnFormat {
    ColumnFormat { name: "c".into(), type_id, varint: 1, size, precision: 0, scale, user_type: 0 }
}

#[test]
fn the_login_record_has_tds5_layout() {
    let rec = login_record("sa", "pw", "cube", "", "utf8");
    // host(31) user(31) pass(31) pid(31) = 124, then the byte orders.
    assert_eq!(&rec[31..33], b"sa");
    assert_eq!(rec[61], 2);
    assert_eq!(&rec[124..130], &[0x03, 0x01, 0x06, 0x0a, 0x09, 0x01]);
    // The capabilities close it.
    assert_eq!(rec[rec.len() - 21], 0xE2);
    assert_eq!(&rec[rec.len() - 18..rec.len() - 15], &[0x01, 0x07, 0x03]);
}

#[test]
fn messages_are_cut_into_packets() {
    let sql = "x".repeat(1000);
    let out = packets(0x0F, &language(&sql));
    assert_eq!(out[0], 0x0F);
    assert_eq!(out[1], 0, "not the last");
    assert_eq!(u16::from_be_bytes([out[2], out[3]]), 512);
    // 1006 bytes: 504 in the first packet, 502 in the last.
    assert_eq!(out.len(), 512 + 8 + 502);
    assert_eq!(out[512 + 1], 1, "the last");
    assert_eq!(language("select 1")[0], 0x21);
}

#[test]
fn decodes_each_type() {
    assert_eq!(decode(&col(56, 4, 0), &(-7i32).to_le_bytes()), json!("-7"));
    assert_eq!(decode(&col(38, 8, 0), &(1i64 << 40).to_le_bytes()), json!("1099511627776"));
    // NUMERIC(10,2) 123.45, then -0.05.
    assert_eq!(decode(&col(108, 0, 2), &[0, 0x30, 0x39]), json!("123.45"));
    assert_eq!(decode(&col(108, 0, 2), &[1, 5]), json!("-0.05"));
    // MONEY 12.3456: 123456 as high/low halves.
    let mut money = 0i32.to_le_bytes().to_vec();
    money.extend_from_slice(&123456u32.to_le_bytes());
    assert_eq!(decode(&col(60, 8, 0), &money), json!("12.3456"));
    // DATETIME 2026-12-05 12:00:00: days since 1900 and 1/300 s.
    let days = (chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap() - chrono::NaiveDate::from_ymd_opt(1900, 1, 1).unwrap()).num_days() as i32;
    let mut dt = days.to_le_bytes().to_vec();
    dt.extend_from_slice(&(12u32 * 3600 * 300).to_le_bytes());
    assert_eq!(decode(&col(61, 8, 0), &dt), json!("2026-12-05T12:00:00.000"));
    assert_eq!(decode(&col(49, 4, 0), &days.to_le_bytes()), json!("2026-12-05T00:00:00.000"));
    assert_eq!(decode(&col(47, 5, 0), b"abc  "), json!("abc  "));
    assert_eq!(decode(&col(104, 1, 0), &[1]), json!(true));
    let uni = ColumnFormat { type_id: 225, user_type: 35, ..col(225, 10, 0) };
    assert_eq!(decode(&uni, &[0x61, 0, 0xe7, 0]), json!("aç"));
}

#[test]
fn parses_a_result_and_errors() {
    // ROWFMT: one INTN(4) column "n"; a row 5; a NULL row; DONE.
    let mut fmt = vec![];
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.push(1);
    fmt.push(b'n');
    fmt.push(0x20);
    fmt.extend_from_slice(&0u32.to_le_bytes());
    fmt.push(38);
    fmt.push(4);
    fmt.push(0);
    let mut data = vec![0xEE];
    data.extend_from_slice(&(fmt.len() as u16).to_le_bytes());
    data.extend_from_slice(&fmt);
    data.extend_from_slice(&[0xD1, 4]);
    data.extend_from_slice(&5i32.to_le_bytes());
    data.extend_from_slice(&[0xD1, 0]);
    data.extend_from_slice(&[0xFD, 0x10, 0, 0, 0, 2, 0, 0, 0]);
    let answers = parse(&data).unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].rows, vec![vec![json!("5")], vec![Value::Null]]);

    // An EED of level 16 is the error.
    let text = b"Invalid column name 'x'.";
    let mut eed = vec![];
    eed.extend_from_slice(&207u32.to_le_bytes());
    eed.push(1);
    eed.push(16);
    eed.push(5);
    eed.extend_from_slice(b"ZZZZZ");
    eed.push(0);
    eed.extend_from_slice(&0u16.to_le_bytes());
    eed.extend_from_slice(&(text.len() as u16).to_le_bytes());
    eed.extend_from_slice(text);
    eed.push(0);
    eed.push(0);
    eed.extend_from_slice(&1u16.to_le_bytes());
    let mut data = vec![0xE5];
    data.extend_from_slice(&(eed.len() as u16).to_le_bytes());
    data.extend_from_slice(&eed);
    data.extend_from_slice(&[0xFD, 0x02, 0, 0, 0, 0, 0, 0, 0]);
    let err = parse(&data).unwrap_err().to_string();
    assert!(err.contains("Invalid column name 'x'. (Msg 207, Level 16)"), "{err}");
}

#[test]
fn parameters_become_literals_outside_quotes() {
    let sql = inline_params("SELECT '?' AS q, \"a?b\" FROM t WHERE a = ? AND b = ? AND c = ?", &[json!("O'Brien"), json!(3), Value::Null]).unwrap();
    assert_eq!(sql, "SELECT '?' AS q, \"a?b\" FROM t WHERE a = 'O''Brien' AND b = 3 AND c = NULL");
    assert!(inline_params("SELECT ?, ?", &[json!(1)]).is_err());
}

#[test]
fn reads_its_settings() {
    let env: HashMap<String, String> = [("CUBEJS_DB_TYPE", "sybaseiq"), ("CUBEJS_DB_HOST", "h"), ("CUBEJS_DB_USER", "u")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let c = SybaseConfig::from_env_source(DriverConfig::from_env_source(&env, None, false).unwrap(), &env, Flavor::Iq).unwrap();
    assert_eq!((c.port, c.charset.as_str()), (2638, "utf8"));
    assert_eq!(generic_of("univarchar"), GenericType::String);
    assert_eq!(generic_of("money"), GenericType::Decimal(None));
}

async fn exec(driver: &SybaseDriver, sql: &str) -> Result<QueryResult> {
    driver.query(sql, &[], &QueryOptions::default()).await
}

/// Against a real ASE (`CUBE_TEST_ASE=host:port`, user `sa`/`myPassword`,
/// database `testdb`): `cargo test -- --ignored live_ase`.
#[tokio::test]
#[ignore]
async fn live_ase() {
    let Ok(at) = std::env::var("CUBE_TEST_ASE") else { return };
    let (host, port) = at.split_once(':').unwrap();
    let env: HashMap<String, String> = [
        ("CUBEJS_DB_TYPE", "sybase"),
        ("CUBEJS_DB_HOST", host),
        ("CUBEJS_DB_PORT", port),
        ("CUBEJS_DB_USER", "sa"),
        ("CUBEJS_DB_PASS", "myPassword"),
        ("CUBEJS_DB_NAME", "testdb"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let driver = SybaseDriver::new(SybaseConfig::from_env_source(DriverConfig::from_env_source(&env, None, false).unwrap(), &env, Flavor::Ase).unwrap()).unwrap();
    driver.test_connection().await.unwrap();
    let _ = exec(&driver, "DROP TABLE cube_tipos").await;
    exec(&driver, "CREATE TABLE cube_tipos (id INT NOT NULL, nome VARCHAR(40) NULL, valor NUMERIC(12,2) NULL, preco MONEY NULL, quando DATETIME NULL, dia DATE NULL, grande BIGINT NULL, ativo BIT NOT NULL, nota FLOAT NULL, texto UNIVARCHAR(20) NULL)").await.unwrap();
    exec(&driver, "INSERT INTO cube_tipos VALUES (1, 'Ana', 1234.5, 12.3456, '2026-12-05 10:20:30.500', '2026-12-05', 9007199254740993, 1, 2.5, 'ação')").await.unwrap();
    exec(&driver, "INSERT INTO cube_tipos VALUES (2, NULL, -0.05, NULL, NULL, NULL, NULL, 0, NULL, NULL)").await.unwrap();
    let r = driver
        .query("SELECT id, nome, valor, preco, quando, dia, grande, ativo, nota, texto FROM cube_tipos WHERE id >= ? ORDER BY id", &[json!(1)], &QueryOptions::default())
        .await
        .unwrap();
    assert_eq!(r.rows[0], vec![json!("1"), json!("Ana"), json!("1234.50"), json!("12.3456"), json!("2026-12-05T10:20:30.500"), json!("2026-12-05T00:00:00.000"), json!("9007199254740993"), json!(true), json!("2.5"), json!("ação")]);
    assert_eq!(r.rows[1][1], Value::Null);
    assert_eq!(r.rows[1][2], json!("-0.05"));
    // Quoted names, TOP, and the planner's month grouping.
    let r = exec(&driver, "SELECT TOP 1 \"id\", DATEADD(month, DATEDIFF(month, '19000101', quando), '19000101') AS m FROM cube_tipos WHERE quando IS NOT NULL").await.unwrap();
    assert_eq!(r.rows[0][1], json!("2026-12-01T00:00:00.000"));
    // The SQL the planner's sybase dialect writes (its snapshots), on real tables.
    let _ = exec(&driver, "DROP TABLE orders").await;
    let _ = exec(&driver, "DROP TABLE users").await;
    exec(&driver, "CREATE TABLE users (id INT NOT NULL, city VARCHAR(20) NULL)").await.unwrap();
    exec(&driver, "CREATE TABLE orders (id INT NOT NULL, user_id INT NULL, amount NUMERIC(10,2) NULL, status VARCHAR(10) NULL, created_at DATETIME NULL)").await.unwrap();
    exec(&driver, "INSERT INTO users VALUES (1, 'Recife')").await.unwrap();
    exec(&driver, "INSERT INTO orders VALUES (1, 1, 10.5, 'shipped', '2024-01-15 10:00:00')").await.unwrap();
    exec(&driver, "INSERT INTO orders VALUES (2, 1, 4.5, 'shipped', '2024-02-03 09:00:00')").await.unwrap();
    let grouped = "SELECT TOP 10 \"users\".city \"users__city\", sum(\"orders\".amount) \"orders__total_amount\" \nFROM  (SELECT * FROM dbo.orders WHERE 1 = 1 AND 1 = 1\n)  AS \"orders\"\nLEFT JOIN  dbo.users  AS \"users\" ON \"orders\".user_id = \"users\".id\nWHERE (\"orders\".status = ?)\nGROUP BY \"users\".city\nORDER BY  2  DESC";
    let r = driver.query(grouped, &[json!("shipped")], &QueryOptions::default()).await.unwrap();
    assert_eq!(r.rows, vec![vec![json!("Recife"), json!("15.00")]]);
    let by_month = "SELECT DATEADD(month, DATEDIFF(month, '19000101', \"orders\".created_at), '19000101') \"orders__created_at_month\", count(\"orders\".id) \"orders__count\" \nFROM  (SELECT * FROM dbo.orders WHERE (created_at >= CONVERT(DATETIME, LEFT(?, 23)) AND created_at <= CONVERT(DATETIME, LEFT(?, 23))) AND 1 = 1\n)  AS \"orders\"\nGROUP BY DATEADD(month, DATEDIFF(month, '19000101', \"orders\".created_at), '19000101')\nORDER BY  1  ASC";
    let r = driver.query(by_month, &[json!("2024-01-01T00:00:00.000"), json!("2024-03-31T23:59:59.999")], &QueryOptions::default()).await.unwrap();
    assert_eq!(r.rows, vec![vec![json!("2024-01-01T00:00:00.000"), json!("1")], vec![json!("2024-02-01T00:00:00.000"), json!("1")]]);
    // Week from Monday: 2024-02-03 was a Saturday.
    let r = exec(&driver, "SELECT DATEADD(day, -((DATEPART(weekday, created_at) + @@datefirst + 5) % 7), DATEADD(day, DATEDIFF(day, '19000101', created_at), '19000101')) FROM orders WHERE id = 2").await.unwrap();
    assert_eq!(r.rows[0][0], json!("2024-01-29T00:00:00.000"));
    // The time series template.
    let r = exec(&driver, "SELECT CONVERT(DATETIME, LEFT(dates.f, 23)) AS \"date_from\" FROM (SELECT '2024-01-01T00:00:00.000' AS f, 'x' AS t UNION ALL SELECT '2024-01-02T00:00:00.000' AS f, 'x' AS t) AS dates").await.unwrap();
    assert_eq!(r.rows.len(), 2);
    exec(&driver, "DROP TABLE orders").await.unwrap();
    exec(&driver, "DROP TABLE users").await.unwrap();
    let tree = driver.tables_schema().await.unwrap();
    assert!(tree["dbo"]["cube_tipos"].iter().any(|c| c.name == "valor"));
    let err = exec(&driver, "SELECT nada FROM cube_tipos").await.unwrap_err().to_string();
    assert!(err.contains("nada"), "{err}");
    exec(&driver, "DROP TABLE cube_tipos").await.unwrap();
}
