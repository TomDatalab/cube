//! Statements that write rows into a connection, in its dialect: quoting,
//! literals, `CREATE TABLE` from the columns' classes, multi-row `INSERT`s
//! and the `DELETE` of an upsert.

use cubeplanner::Dialect;

use super::duck::{Cell, Class};

/// An identifier quoted for `dialect`.
pub fn quote(dialect: Dialect, name: &str) -> String {
    match dialect {
        Dialect::MySql | Dialect::BigQuery | Dialect::Databricks | Dialect::Hive | Dialect::MongoBi => {
            format!("`{}`", name.replace('`', "``"))
        }
        Dialect::MsSql | Dialect::Sybase => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A table name (`schema.table` allowed), each part quoted unless it
/// already is.
pub fn table(dialect: Dialect, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Name the table".into());
    }
    if name.contains(';') || name.contains("--") || name.contains("/*") {
        return Err(format!("{name} is not a table name"));
    }
    Ok(name
        .split('.')
        .map(|p| {
            let p = p.trim();
            let quoted = (p.starts_with('"') && p.ends_with('"')) || (p.starts_with('`') && p.ends_with('`')) || (p.starts_with('[') && p.ends_with(']'));
            if quoted && p.len() > 1 { p.to_string() } else { quote(dialect, p) }
        })
        .collect::<Vec<_>>()
        .join("."))
}

fn escapes_backslash(dialect: Dialect) -> bool {
    matches!(dialect, Dialect::MySql | Dialect::ClickHouse | Dialect::BigQuery | Dialect::Databricks | Dialect::Hive | Dialect::MongoBi)
}

/// A string literal for `dialect`.
pub fn string(dialect: Dialect, text: &str) -> String {
    let mut t = text.replace('\0', "");
    if escapes_backslash(dialect) {
        t = t.replace('\\', "\\\\");
    }
    let prefix = if matches!(dialect, Dialect::MsSql) { "N" } else { "" };
    format!("{prefix}'{}'", t.replace('\'', "''"))
}

/// A value of `class` as a literal.
pub fn literal(dialect: Dialect, class: Class, cell: &Cell) -> String {
    match cell {
        Cell::Null => "NULL".into(),
        Cell::Int(i) => i.to_string(),
        Cell::Float(f) if f.is_finite() => {
            let s = f.to_string();
            if s.contains(['.', 'e', 'E']) { s } else { format!("{s}.0") }
        }
        Cell::Float(_) => "NULL".into(),
        Cell::Bool(b) => match dialect {
            Dialect::MsSql | Dialect::Sybase | Dialect::Oracle => (if *b { "1" } else { "0" }).into(),
            Dialect::Sqlite => (if *b { "1" } else { "0" }).into(),
            _ => (if *b { "TRUE" } else { "FALSE" }).into(),
        },
        Cell::Text(t) if class == Class::Decimal && t.parse::<f64>().is_ok() => t.clone(),
        Cell::Text(t) => match (class, dialect) {
            (Class::Date, Dialect::Oracle) => format!("DATE {}", string(dialect, t)),
            (Class::Timestamp, Dialect::Oracle) => format!("TIMESTAMP {}", string(dialect, t)),
            _ => string(dialect, t),
        },
    }
}

/// The column type of a class in `dialect` (`duck` = the DuckDB type, for
/// decimals).
pub fn column_type(dialect: Dialect, class: Class, duck: &str) -> String {
    let decimal = if duck.to_uppercase().starts_with("DECIMAL") { duck.to_uppercase() } else { "DECIMAL(38,0)".into() };
    let t = match dialect {
        Dialect::ClickHouse => match class {
            Class::Int => "Int64".to_string(),
            Class::Float => "Float64".into(),
            Class::Decimal => decimal.replace("DECIMAL", "Decimal"),
            Class::Bool => "Bool".into(),
            Class::Date => "Date32".into(),
            Class::Timestamp => "DateTime64(6)".into(),
            Class::Time | Class::Text => "String".into(),
        },
        Dialect::MsSql | Dialect::Sybase => match class {
            Class::Int => "BIGINT".to_string(),
            Class::Float => "FLOAT".into(),
            Class::Decimal => decimal,
            Class::Bool => "BIT".into(),
            Class::Date => "DATE".into(),
            Class::Timestamp => "DATETIME2".into(),
            Class::Time => "TIME".into(),
            Class::Text => "NVARCHAR(MAX)".into(),
        },
        Dialect::MySql => match class {
            Class::Int => "BIGINT".to_string(),
            Class::Float => "DOUBLE".into(),
            Class::Decimal => decimal,
            Class::Bool => "BOOLEAN".into(),
            Class::Date => "DATE".into(),
            Class::Timestamp => "DATETIME(6)".into(),
            Class::Time => "TIME".into(),
            Class::Text => "TEXT".into(),
        },
        Dialect::Sqlite => match class {
            Class::Int | Class::Bool => "INTEGER".to_string(),
            Class::Float => "REAL".into(),
            Class::Decimal => "NUMERIC".into(),
            _ => "TEXT".into(),
        },
        Dialect::Oracle => match class {
            Class::Int => "NUMBER(19)".to_string(),
            Class::Float => "BINARY_DOUBLE".into(),
            Class::Decimal => decimal.replace("DECIMAL", "NUMBER"),
            Class::Bool => "NUMBER(1)".into(),
            Class::Date => "DATE".into(),
            Class::Timestamp => "TIMESTAMP".into(),
            Class::Time | Class::Text => "CLOB".into(),
        },
        _ => match class {
            Class::Int => "BIGINT".to_string(),
            Class::Float => "DOUBLE PRECISION".into(),
            Class::Decimal => decimal,
            Class::Bool => "BOOLEAN".into(),
            Class::Date => "DATE".into(),
            Class::Timestamp => "TIMESTAMP".into(),
            Class::Time => "TIME".into(),
            Class::Text => match dialect {
                Dialect::Snowflake | Dialect::Trino | Dialect::Presto => "VARCHAR".into(),
                Dialect::Databricks | Dialect::Hive | Dialect::BigQuery => "STRING".into(),
                _ => "TEXT".into(),
            },
        },
    };
    if dialect == Dialect::ClickHouse {
        format!("Nullable({t})")
    } else {
        t
    }
}

/// The sort and partition keys of a new table (SofiaDB/ClickHouse only).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableKeys {
    /// Columns, in order.
    pub order_by: Vec<String>,
    /// One expression over the columns, e.g. `deployment, toYYYYMM(start_key)`.
    pub partition_by: Option<String>,
}

impl TableKeys {
    fn is_empty(&self) -> bool {
        self.order_by.is_empty() && self.partition_by.as_deref().is_none_or(|p| p.trim().is_empty())
    }
}

/// Whether `name` is a word of `expr` (not part of a longer identifier).
fn names_column(expr: &str, name: &str) -> bool {
    expr.split(|ch: char| !(ch.is_alphanumeric() || ch == '_')).any(|w| w == name)
}

/// `CREATE TABLE` for the columns (name, class, DuckDB type). Columns in the
/// keys are created not nullable: ClickHouse keys cannot be.
pub fn create_table(dialect: Dialect, table: &str, columns: &[(String, Class, String)], keys: &TableKeys) -> Result<String, String> {
    if !keys.is_empty() && dialect != Dialect::ClickHouse {
        return Err("Order and partition keys apply to SofiaDB/ClickHouse tables only".into());
    }
    for k in &keys.order_by {
        if !columns.iter().any(|(n, _, _)| n == k) {
            return Err(format!("The order key {k} is not a column of the table"));
        }
    }
    let partition = keys.partition_by.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let defs: Vec<String> = columns
        .iter()
        .map(|(n, c, d)| {
            let key = keys.order_by.contains(n) || partition.is_some_and(|p| names_column(p, n));
            let t = column_type(dialect, *c, d);
            let t = if key { t.strip_prefix("Nullable(").and_then(|x| x.strip_suffix(')')).map(str::to_string).unwrap_or(t) } else { t };
            format!("{} {t}", quote(dialect, n))
        })
        .collect();
    let engine = if dialect == Dialect::ClickHouse {
        let order = if keys.order_by.is_empty() {
            "tuple()".to_string()
        } else {
            format!("({})", keys.order_by.iter().map(|k| quote(dialect, k)).collect::<Vec<_>>().join(", "))
        };
        let part = partition.map(|p| format!(" PARTITION BY ({p})")).unwrap_or_default();
        format!(" ENGINE = MergeTree{part} ORDER BY {order}")
    } else {
        String::new()
    };
    Ok(format!("CREATE TABLE {table} ({}){engine}", defs.join(", ")))
}

pub fn drop_table(dialect: Dialect, table: &str) -> String {
    match dialect {
        Dialect::Oracle => format!("BEGIN EXECUTE IMMEDIATE 'DROP TABLE {}'; EXCEPTION WHEN OTHERS THEN NULL; END;", table.replace('\'', "''")),
        _ => format!("DROP TABLE IF EXISTS {table}"),
    }
}

pub fn empty_table(dialect: Dialect, table: &str) -> String {
    match dialect {
        Dialect::Sqlite => format!("DELETE FROM {table}"),
        _ => format!("TRUNCATE TABLE {table}"),
    }
}

/// One `INSERT` of every row of `batch`.
pub fn insert(dialect: Dialect, table: &str, names: &[String], classes: &[Class], batch: &[Vec<Cell>]) -> String {
    let cols: Vec<String> = names.iter().map(|n| quote(dialect, n)).collect();
    let rows: Vec<String> = batch
        .iter()
        .map(|row| {
            let values: Vec<String> = row.iter().zip(classes).map(|(cell, class)| literal(dialect, *class, cell)).collect();
            format!("({})", values.join(", "))
        })
        .collect();
    if dialect == Dialect::Oracle {
        let parts: Vec<String> = rows.iter().map(|r| format!("INTO {table} ({}) VALUES {r}", cols.join(", "))).collect();
        return format!("INSERT ALL {} SELECT 1 FROM DUAL", parts.join(" "));
    }
    format!("INSERT INTO {table} ({}) VALUES {}", cols.join(", "), rows.join(", "))
}

/// The `DELETE` of the rows whose `keys` match a row of `batch` (upsert).
pub fn delete_keys(dialect: Dialect, table: &str, names: &[String], classes: &[Class], keys: &[usize], batch: &[Vec<Cell>]) -> String {
    let conds: Vec<String> = batch
        .iter()
        .map(|row| {
            let parts: Vec<String> = keys
                .iter()
                .map(|&k| match &row[k] {
                    Cell::Null => format!("{} IS NULL", quote(dialect, &names[k])),
                    cell => format!("{} = {}", quote(dialect, &names[k]), literal(dialect, classes[k], cell)),
                })
                .collect();
            format!("({})", parts.join(" AND "))
        })
        .collect();
    format!("DELETE FROM {table} WHERE {}", conds.join(" OR "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_and_strings_follow_the_dialect() {
        assert_eq!(table(Dialect::Postgres, "public.orders").unwrap(), "\"public\".\"orders\"");
        assert_eq!(table(Dialect::MySql, "shop.or`ders").unwrap(), "`shop`.`or``ders`");
        assert_eq!(table(Dialect::MsSql, "dbo.[My Table]").unwrap(), "[dbo].[My Table]");
        assert!(table(Dialect::Postgres, "x; DROP TABLE y").is_err());
        assert_eq!(string(Dialect::ClickHouse, "a\\b'c"), "'a\\\\b''c'");
        assert_eq!(string(Dialect::Postgres, "a\\b'c"), "'a\\b''c'");
    }

    #[test]
    fn inserts_carry_typed_literals() {
        let sql = insert(
            Dialect::Postgres,
            "\"t\"",
            &["id".into(), "price".into(), "ok".into(), "name".into(), "amount".into()],
            &[Class::Int, Class::Float, Class::Bool, Class::Text, Class::Decimal],
            &[vec![Cell::Int(1), Cell::Float(2.0), Cell::Bool(true), Cell::Text("O'Neil".into()), Cell::Text("10.50".into())], vec![Cell::Null, Cell::Float(f64::NAN), Cell::Bool(false), Cell::Null, Cell::Null]],
        );
        assert_eq!(sql, "INSERT INTO \"t\" (\"id\", \"price\", \"ok\", \"name\", \"amount\") VALUES (1, 2.0, TRUE, 'O''Neil', 10.50), (NULL, NULL, FALSE, NULL, NULL)");
    }

    #[test]
    fn tables_are_created_with_the_dialects_types() {
        let cols = vec![("id".to_string(), Class::Int, "BIGINT".to_string()), ("v".to_string(), Class::Decimal, "DECIMAL(10,2)".to_string())];
        let none = TableKeys::default();
        assert_eq!(create_table(Dialect::Postgres, "\"t\"", &cols, &none).unwrap(), "CREATE TABLE \"t\" (\"id\" BIGINT, \"v\" DECIMAL(10,2))");
        assert_eq!(
            create_table(Dialect::ClickHouse, "\"t\"", &cols, &none).unwrap(),
            "CREATE TABLE \"t\" (\"id\" Nullable(Int64), \"v\" Nullable(Decimal(10,2))) ENGINE = MergeTree ORDER BY tuple()"
        );
    }

    fn catalog_columns() -> Vec<(String, Class, String)> {
        vec![
            ("deployment".to_string(), Class::Text, "VARCHAR".to_string()),
            ("start_time".to_string(), Class::Timestamp, "TIMESTAMP".to_string()),
            ("folder".to_string(), Class::Text, "VARCHAR".to_string()),
            ("n".to_string(), Class::Int, "BIGINT".to_string()),
        ]
    }

    fn catalog_keys() -> TableKeys {
        TableKeys { order_by: vec!["folder".into(), "start_time".into()], partition_by: Some("deployment, toYYYYMM(start_time)".into()) }
    }

    #[test]
    fn clickhouse_table_with_keys() {
        assert_eq!(
            create_table(Dialect::ClickHouse, "\"t\"", &catalog_columns(), &catalog_keys()).unwrap(),
            "CREATE TABLE \"t\" (\"deployment\" String, \"start_time\" DateTime64(6), \"folder\" String, \"n\" Nullable(Int64)) ENGINE = MergeTree PARTITION BY (deployment, toYYYYMM(start_time)) ORDER BY (\"folder\", \"start_time\")"
        );
    }

    #[test]
    fn keys_rejected_outside_clickhouse() {
        let e = create_table(Dialect::Postgres, "\"t\"", &catalog_columns(), &catalog_keys()).unwrap_err();
        assert_eq!(e, "Order and partition keys apply to SofiaDB/ClickHouse tables only");
    }

    #[test]
    fn unknown_order_column_is_an_error() {
        let keys = TableKeys { order_by: vec!["nope".into()], partition_by: None };
        let e = create_table(Dialect::ClickHouse, "\"t\"", &catalog_columns(), &keys).unwrap_err();
        assert!(e.contains("nope"), "{e}");
    }

    #[test]
    fn an_upsert_deletes_the_rows_of_its_keys() {
        let sql = delete_keys(Dialect::Postgres, "\"t\"", &["id".into(), "v".into()], &[Class::Int, Class::Text], &[0], &[vec![Cell::Int(1), Cell::Null], vec![Cell::Null, Cell::Null]]);
        assert_eq!(sql, "DELETE FROM \"t\" WHERE (\"id\" = 1) OR (\"id\" IS NULL)");
    }
}
