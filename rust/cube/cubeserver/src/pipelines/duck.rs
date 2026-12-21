//! The DuckDB of a run: one in-memory database on a thread of its own (a
//! DuckDB connection is used by one thread at a time), reached through
//! [`Duck::call`]. It is sandboxed: once the extensions are loaded, files
//! are read and written only under the run's work directory.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;

use duckdb::Connection;

use super::compile::{literal, Col};

type Job = Box<dyn FnOnce(&Connection) + Send>;

/// What a run asks of DuckDB.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub threads: u32,
    pub memory_limit_mb: u64,
    /// Load the Excel extension (XLSX read or written).
    pub excel: bool,
}

pub struct Duck {
    tx: Option<mpsc::Sender<Job>>,
    interrupt: Arc<duckdb::InterruptHandle>,
    dir: PathBuf,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Duck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Duck").field("dir", &self.dir).finish()
    }
}

fn configure(conn: &Connection, dir: &Path, options: &Options) -> Result<(), String> {
    let tmp = dir.join("spill");
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let mut sql = vec![
        format!("SET temp_directory = {}", literal(&tmp.to_string_lossy())),
        "SET preserve_insertion_order = true".to_string(),
        "SET autoinstall_known_extensions = false".to_string(),
    ];
    if options.threads > 0 {
        sql.push(format!("SET threads = {}", options.threads));
    }
    if options.memory_limit_mb > 0 {
        sql.push(format!("SET memory_limit = '{}MB'", options.memory_limit_mb));
    }
    if let Ok(dir) = std::env::var("CUBE_DUCKDB_EXTENSIONS") {
        sql.push(format!("SET extension_directory = {}", literal(&dir)));
    }
    conn.execute_batch(&sql.join(";\n")).map_err(|e| format!("DuckDB: {e}"))?;
    for ext in ["parquet", "json"] {
        conn.execute_batch(&format!("LOAD {ext}")).map_err(|e| format!("DuckDB cannot load {ext}: {e}"))?;
    }
    if options.excel {
        conn.execute_batch("LOAD excel").map_err(|e| format!("DuckDB cannot load excel (XLSX): {e}"))?;
    }
    // From here on only the work directory is reachable.
    conn.execute_batch(&format!(
        "SET allowed_directories = [{}]; SET enable_external_access = false; SET lock_configuration = true",
        literal(&dir.to_string_lossy())
    ))
    .map_err(|e| format!("DuckDB sandbox: {e}"))?;
    Ok(())
}

impl Duck {
    /// A database whose files live under `dir` (created).
    pub fn open(dir: PathBuf, options: &Options) -> Result<Duck, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("Work directory: {e}"))?;
        let conn = Connection::open_in_memory().map_err(|e| format!("DuckDB: {e}"))?;
        configure(&conn, &dir, options)?;
        let interrupt = conn.interrupt_handle();
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new()
            .name("pipeline-duckdb".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    // a panic answers nothing (the caller sees "stopped") but
                    // keeps the database for the next job
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&conn)));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Duck { tx: Some(tx), interrupt, dir, thread: Some(thread) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs `f` on the database's thread.
    pub async fn call<R, F>(&self, f: F) -> Result<R, String>
    where
        R: Send + 'static,
        F: FnOnce(&Connection) -> Result<R, String> + Send + 'static,
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move |conn| {
            let _ = tx.send(f(conn));
        });
        self.tx
            .as_ref()
            .ok_or("DuckDB is closed")?
            .send(job)
            .map_err(|_| "DuckDB stopped".to_string())?;
        rx.await.map_err(|_| "DuckDB stopped".to_string())?
    }

    pub fn interrupter(&self) -> Arc<duckdb::InterruptHandle> {
        self.interrupt.clone()
    }

    /// Stops the statement running now (cancel, timeout).
    pub fn interrupt(&self) {
        self.interrupt.interrupt();
    }
}

impl Drop for Duck {
    fn drop(&mut self) {
        self.interrupt.interrupt();
        self.tx.take();
        if let Some(t) = self.thread.take() {
            // the thread ends once its queue is closed; do not wait for it
            drop(t);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The columns of a relation or a query.
pub fn describe(conn: &Connection, relation: &str) -> Result<Vec<Col>, String> {
    let mut stmt = conn.prepare(&format!("DESCRIBE SELECT * FROM {relation}")).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok(Col { name: r.get::<_, String>(0)?, ty: r.get::<_, String>(1)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

pub fn count(conn: &Connection, relation: &str) -> Result<u64, String> {
    conn.query_row(&format!("SELECT count(*) FROM {relation}"), [], |r| r.get::<_, i64>(0))
        .map(|n| n.max(0) as u64)
        .map_err(|e| e.to_string())
}

/// What a column is read as in Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Int,
    Float,
    /// Exact numbers, read as text and written unquoted.
    Decimal,
    Bool,
    Date,
    Timestamp,
    Time,
    Text,
}

impl Class {
    pub fn of(ty: &str) -> Class {
        let t = ty.to_uppercase();
        match t.as_str() {
            "BIGINT" | "INTEGER" | "SMALLINT" | "TINYINT" | "UINTEGER" | "USMALLINT" | "UTINYINT" => Class::Int,
            "UBIGINT" | "HUGEINT" | "UHUGEINT" => Class::Decimal,
            "DOUBLE" | "FLOAT" | "REAL" => Class::Float,
            "BOOLEAN" => Class::Bool,
            "DATE" => Class::Date,
            "TIME" => Class::Time,
            _ if t.starts_with("DECIMAL") => Class::Decimal,
            _ if t.starts_with("TIMESTAMP") => Class::Timestamp,
            _ => Class::Text,
        }
    }

    /// The expression that reads column `q` (quoted) as this class.
    fn cast(self, q: &str) -> String {
        match self {
            Class::Int => format!("CAST({q} AS BIGINT)"),
            Class::Float => format!("CAST({q} AS DOUBLE)"),
            Class::Bool => q.to_string(),
            Class::Timestamp => format!("strftime(CAST({q} AS TIMESTAMP), '%Y-%m-%d %H:%M:%S.%f')"),
            _ => format!("CAST({q} AS VARCHAR)"),
        }
    }
}

/// A value read from DuckDB.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
}

impl Cell {
    pub fn text(&self) -> Option<String> {
        match self {
            Cell::Null => None,
            Cell::Int(i) => Some(i.to_string()),
            Cell::Float(f) => Some(f.to_string()),
            Cell::Bool(b) => Some(b.to_string()),
            Cell::Text(t) => Some(t.clone()),
        }
    }

    pub fn json(&self) -> serde_json::Value {
        match self {
            Cell::Null => serde_json::Value::Null,
            Cell::Int(i) => (*i).into(),
            Cell::Float(f) => serde_json::Number::from_f64(*f).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null),
            Cell::Bool(b) => (*b).into(),
            Cell::Text(t) => t.clone().into(),
        }
    }
}

/// The SELECT that reads `relation` with each column as its class.
pub fn typed_select(relation: &str, columns: &[Col]) -> (String, Vec<Class>) {
    let classes: Vec<Class> = columns.iter().map(|c| Class::of(&c.ty)).collect();
    let exprs: Vec<String> = columns
        .iter()
        .zip(&classes)
        .map(|(c, k)| {
            let q = super::compile::ident(&c.name);
            format!("{} AS {q}", k.cast(&q))
        })
        .collect();
    let list = if exprs.is_empty() { "NULL AS \"_\"".to_string() } else { exprs.join(", ") };
    (format!("SELECT {list} FROM {relation}"), classes)
}

/// Runs `select` and hands its rows to `each` in batches of `size` until it
/// answers false.
pub fn for_each_batch(
    conn: &Connection,
    select: &str,
    width: usize,
    size: usize,
    mut each: impl FnMut(Vec<Vec<Cell>>) -> bool,
) -> Result<u64, String> {
    use duckdb::types::ValueRef;
    let mut stmt = conn.prepare(select).map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    let mut batch = Vec::with_capacity(size);
    let mut total = 0u64;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            let v = row.get_ref(i).map_err(|e| e.to_string())?;
            cells.push(match v {
                ValueRef::Null => Cell::Null,
                ValueRef::Boolean(b) => Cell::Bool(b),
                ValueRef::TinyInt(n) => Cell::Int(n as i64),
                ValueRef::SmallInt(n) => Cell::Int(n as i64),
                ValueRef::Int(n) => Cell::Int(n as i64),
                ValueRef::BigInt(n) => Cell::Int(n),
                ValueRef::UTinyInt(n) => Cell::Int(n as i64),
                ValueRef::USmallInt(n) => Cell::Int(n as i64),
                ValueRef::UInt(n) => Cell::Int(n as i64),
                ValueRef::Float(f) => Cell::Float(f as f64),
                ValueRef::Double(f) => Cell::Float(f),
                ValueRef::Text(t) => Cell::Text(String::from_utf8_lossy(t).into_owned()),
                other => Cell::Text(format!("{other:?}")),
            });
        }
        batch.push(cells);
        total += 1;
        if batch.len() >= size && !each(std::mem::replace(&mut batch, Vec::with_capacity(size))) {
            return Ok(total);
        }
    }
    if !batch.is_empty() {
        each(batch);
    }
    Ok(total)
}

/// Loads typed columns into a new table `relation`.
pub fn load_columns(conn: &Connection, relation_name: &str, columns: &[(String, super::formats::Column)]) -> Result<u64, String> {
    use super::formats::Column;
    use duckdb::types::Value;
    let defs: Vec<String> = columns.iter().map(|(n, c)| format!("{} {}", super::compile::ident(n), c.duck_type())).collect();
    conn.execute_batch(&format!("CREATE OR REPLACE TABLE {} ({})", super::compile::ident(relation_name), defs.join(", ")))
        .map_err(|e| e.to_string())?;
    let rows = columns.first().map(|(_, c)| c.len()).unwrap_or(0);
    let mut app = conn.appender(relation_name).map_err(|e| e.to_string())?;
    for i in 0..rows {
        let values: Vec<Value> = columns
            .iter()
            .map(|(_, c)| match c {
                Column::Float(v) => v[i].map(Value::Double).unwrap_or(Value::Null),
                Column::Int(v) => v[i].map(Value::BigInt).unwrap_or(Value::Null),
                Column::Bool(v) => v[i].map(Value::Boolean).unwrap_or(Value::Null),
                Column::Text(v) => v[i].clone().map(Value::Text).unwrap_or(Value::Null),
            })
            .collect();
        app.append_row(duckdb::appender_params_from_iter(values)).map_err(|e| e.to_string())?;
    }
    app.flush().map_err(|e| e.to_string())?;
    Ok(rows as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn duck() -> Duck {
        let dir = std::env::temp_dir().join(format!("cube-duck-test-{}", uuid::Uuid::new_v4()));
        Duck::open(dir, &Options::default()).unwrap()
    }

    #[tokio::test]
    async fn the_database_reads_its_work_directory_only() {
        let d = duck();
        let inside = d.dir().join("a.csv");
        std::fs::write(&inside, "x,y\n1,2\n").unwrap();
        let path = inside.to_string_lossy().to_string();
        let n = d.call(move |c| count(c, &format!("read_csv({})", literal(&path)))).await.unwrap();
        assert_eq!(n, 1);
        let outside = d.call(|c| count(c, "read_csv('/etc/hostname')")).await;
        assert!(outside.is_err(), "{outside:?}");
        let settings = d.call(|c| c.execute_batch("SET enable_external_access = true").map_err(|e| e.to_string())).await;
        assert!(settings.is_err());
    }

    #[tokio::test]
    async fn typed_rows_come_in_batches() {
        let d = duck();
        let total = d
            .call(|c| {
                c.execute_batch("CREATE TABLE t AS SELECT range AS i, range * 1.5::DOUBLE AS f, 'x' || range AS s, range % 2 = 0 AS b, DATE '2026-01-01' + CAST(range AS INTEGER) AS d FROM range(5)")
                    .map_err(|e| e.to_string())?;
                let cols = describe(c, "t")?;
                let (sql, classes) = typed_select("t", &cols);
                assert_eq!(classes, vec![Class::Int, Class::Float, Class::Text, Class::Bool, Class::Date]);
                let mut seen = Vec::new();
                let n = for_each_batch(c, &sql, cols.len(), 2, |b| {
                    seen.push(b);
                    true
                })?;
                assert_eq!(seen.len(), 3);
                assert_eq!(seen[0][1], vec![Cell::Int(1), Cell::Float(1.5), Cell::Text("x1".into()), Cell::Bool(false), Cell::Text("2026-01-02".into())]);
                Ok(n)
            })
            .await
            .unwrap();
        assert_eq!(total, 5);
    }

    #[tokio::test]
    async fn columns_are_appended_into_a_table() {
        use super::super::formats::Column;
        let d = duck();
        let n = d
            .call(|c| {
                load_columns(c, "n_h5", &[("v".into(), Column::Float(vec![Some(1.0), None])), ("k".into(), Column::Text(vec![Some("a".into()), Some("b".into())]))])?;
                count(c, "\"n_h5\"")
            })
            .await
            .unwrap();
        assert_eq!(n, 2);
    }
}
