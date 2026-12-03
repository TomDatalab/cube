//! What a model's SQL may run on an API connection: one `SELECT`.
//!
//! The DuckDB of a connection may read and write the directories of the
//! entities it shows (DuckDB's `allowed_directories` does not tell the
//! two apart), and those directories are shared with every connection
//! that reads the entity. So a statement is checked before any of it runs:
//! DuckDB parses and binds it, and only one statement of type `SELECT`
//! (`WITH`, `VALUES`, set operations, `DESCRIBE`...) passes. `COPY ... TO`,
//! `EXPORT`, `CREATE`, `SET`, `ATTACH`, `EXPLAIN ANALYZE` or several
//! statements are refused unrun.
//!
//! The check runs in a database of its own: binding some statements has
//! effects (`EXPORT` creates its directory), and duckdb-rs's `prepare`
//! runs every statement of a text but the last. That database has the
//! connection's schema as typed, empty views, and may read only the
//! connection's own table files, by exact path, and no directory: binding
//! there creates nothing, and a direct read of any other file is refused.

use std::sync::Mutex;

use duckdb::ffi;

use crate::error::{DriverError, Result};

/// The check's own database and connection (DuckDB's C API).
pub struct SelectChecker {
    db: ffi::duckdb_database,
    con: Mutex<ffi::duckdb_connection>,
}

// The connection is used under the mutex; the database is only opened and
// closed.
unsafe impl Send for SelectChecker {}
unsafe impl Sync for SelectChecker {}

fn refused(message: String) -> DriverError {
    DriverError::Database {
        message,
        code: None,
    }
}

fn text_of(ptr: *const std::os::raw::c_char, fallback: &str) -> String {
    if ptr.is_null() {
        fallback.to_string()
    } else {
        unsafe { std::ffi::CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

impl SelectChecker {
    /// An in-memory database where `schema` (the `CREATE` statements of
    /// the connection's schema and its typed, empty views, and the
    /// `allowed_paths` it may read) is run, then file access is closed
    /// (but for those paths) and the settings locked.
    pub fn new(schema: &[String]) -> Result<Self> {
        let mut db: ffi::duckdb_database = std::ptr::null_mut();
        let mut error: *mut std::os::raw::c_char = std::ptr::null_mut();
        let rc = unsafe { ffi::duckdb_open_ext(c":memory:".as_ptr(), &mut db, std::ptr::null_mut(), &mut error) };
        if rc != ffi::DuckDBSuccess {
            let message = text_of(error, "cannot open");
            if !error.is_null() {
                unsafe { ffi::duckdb_free(error.cast()) };
            }
            return Err(refused(format!("the statement check cannot start: {message}")));
        }
        let mut con: ffi::duckdb_connection = std::ptr::null_mut();
        if unsafe { ffi::duckdb_connect(db, &mut con) } != ffi::DuckDBSuccess {
            unsafe { ffi::duckdb_close(&mut db) };
            return Err(refused("the statement check cannot connect".to_string()));
        }
        let checker = Self {
            db,
            con: Mutex::new(con),
        };
        // The extensions the connection's DuckDB has (a model may call
        // their functions), when they load.
        for sql in ["LOAD parquet", "LOAD json"] {
            let _ = checker.run(sql);
        }
        for sql in schema {
            checker.run(sql)?;
        }
        for sql in [
            "SET enable_external_access = false",
            "SET lock_configuration = true",
        ] {
            checker.run(sql)?;
        }
        Ok(checker)
    }

    /// Runs `sql` (the checker's own set-up).
    fn run(&self, sql: &str) -> Result<()> {
        let text = std::ffi::CString::new(sql).map_err(|e| refused(e.to_string()))?;
        let con = self
            .con
            .lock()
            .map_err(|_| DriverError::Other("statement check mutex poisoned".to_string()))?;
        let mut result: ffi::duckdb_result = unsafe { std::mem::zeroed() };
        let rc = unsafe { ffi::duckdb_query(*con, text.as_ptr(), &mut result) };
        let out = if rc == ffi::DuckDBSuccess {
            Ok(())
        } else {
            Err(refused(text_of(
                unsafe { ffi::duckdb_result_error(&mut result) },
                "failed",
            )))
        };
        unsafe { ffi::duckdb_destroy_result(&mut result) };
        out
    }

    /// `Ok` when `sql` is one statement DuckDB parses and binds as a
    /// `SELECT`; nothing of it runs.
    pub fn check(&self, sql: &str) -> Result<()> {
        let text = std::ffi::CString::new(sql)
            .map_err(|_| refused("a statement may not hold a NUL character".to_string()))?;
        let con = self
            .con
            .lock()
            .map_err(|_| DriverError::Other("statement check mutex poisoned".to_string()))?;
        let mut extracted: ffi::duckdb_extracted_statements = std::ptr::null_mut();
        let count = unsafe { ffi::duckdb_extract_statements(*con, text.as_ptr(), &mut extracted) };
        let checked = if count == 0 {
            Err(refused(text_of(
                unsafe { ffi::duckdb_extract_statements_error(extracted) },
                "no statement",
            )))
        } else if count > 1 {
            Err(refused(
                "only one statement may run at a time on this connection".to_string(),
            ))
        } else {
            let mut prepared: ffi::duckdb_prepared_statement = std::ptr::null_mut();
            let rc = unsafe {
                ffi::duckdb_prepare_extracted_statement(*con, extracted, 0, &mut prepared)
            };
            let out = if rc != ffi::DuckDBSuccess {
                Err(refused(text_of(
                    unsafe { ffi::duckdb_prepare_error(prepared) },
                    "the statement cannot be prepared",
                )))
            } else if unsafe { ffi::duckdb_prepared_statement_type(prepared) }
                == ffi::duckdb_statement_type_DUCKDB_STATEMENT_TYPE_SELECT
            {
                Ok(())
            } else {
                Err(refused(
                    "this connection is read-only: only a SELECT may run on it".to_string(),
                ))
            };
            unsafe { ffi::duckdb_destroy_prepare(&mut prepared) };
            out
        };
        unsafe { ffi::duckdb_destroy_extracted(&mut extracted) };
        checked
    }
}

impl Drop for SelectChecker {
    fn drop(&mut self) {
        if let Ok(con) = self.con.get_mut() {
            unsafe { ffi::duckdb_disconnect(con) };
        }
        unsafe { ffi::duckdb_close(&mut self.db) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker() -> SelectChecker {
        SelectChecker::new(&[
            "CREATE SCHEMA s".to_string(),
            "CREATE VIEW s.t AS SELECT CAST(NULL AS DATE) AS d, CAST(NULL AS BIGINT) AS n WHERE false"
                .to_string(),
        ])
        .unwrap()
    }

    #[test]
    fn only_one_select_passes() {
        let c = checker();
        for ok in [
            "SELECT count(*) FROM s.t",
            "WITH x AS (SELECT * FROM s.t) SELECT n FROM x WHERE d > ? ORDER BY 1 LIMIT 10",
            "SELECT 1 UNION ALL SELECT 2",
            "VALUES (1), (2)",
            "SELECT 1;",
        ] {
            c.check(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for bad in [
            "COPY (SELECT 1) TO '/tmp/x.parquet'",
            "SELECT 1; SELECT 2",
            "COPY (SELECT 1) TO '/tmp/x.csv'; SELECT 1",
            "CREATE TABLE x AS SELECT 1",
            "INSERT INTO s.t VALUES (NULL, 1)",
            "SET enable_external_access = true",
            "ATTACH '/tmp/x.duckdb'",
            "EXPORT DATABASE '/tmp/x'",
            "EXPLAIN ANALYZE SELECT 1",
            "DROP VIEW s.t",
            "SELECT * FROM read_parquet('/etc/passwd')",
            "",
        ] {
            assert!(c.check(bad).is_err(), "passed: {bad}");
        }
        // Nothing of it ran: the view is there, unchanged.
        c.check("SELECT d, n FROM s.t").unwrap();
    }
}
