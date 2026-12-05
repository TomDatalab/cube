//! A driver table as a DataFusion table, with column, filter and limit
//! pushdown: the source database receives only the columns the query uses,
//! the filters that translate to plain SQL and, when nothing stays above the
//! scan, the limit.

use std::cell::Cell;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::catalog::{Session, TableProvider};
use datafusion::common::ScalarValue;
use datafusion::datasource::memory::MemorySourceConfig;
use datafusion::error::{DataFusionError, Result as DfResult};
use datafusion::execution::memory_pool::{MemoryConsumer, MemoryReservation};
use datafusion::logical_expr::expr::{Between, BinaryExpr, Cast, InList, Like, TryCast};
use datafusion::logical_expr::{Expr, Operator, TableProviderFilterPushDown, TableType};
use datafusion::physical_plan::ExecutionPlan;

use crate::driver::Driver;
use crate::types::{Column, QueryOptions};

/// One table of one connection, read through its driver.
pub struct SourceTable {
    connection: String,
    schema: String,
    table: String,
    driver: Arc<dyn Driver>,
    columns: Vec<Column>,
    arrow_schema: SchemaRef,
    dialect: SourceDialect,
    /// The most rows one scan may read (`CUBEJS_FEDERATION_MAX_ROWS`).
    max_rows: usize,
    /// The memory of the batches this table has read, held against the
    /// session's pool until the table is dropped (with the query's
    /// `SessionContext`): the batches live in the plan for the whole query.
    reservations: Mutex<Vec<MemoryReservation>>,
}

impl SourceTable {
    pub fn new(
        connection: impl Into<String>,
        schema: impl Into<String>,
        table: impl Into<String>,
        driver: Arc<dyn Driver>,
        columns: Vec<Column>,
    ) -> Self {
        let arrow_schema = super::convert::schema_for(&columns);
        let dialect = SourceDialect::of(driver.as_ref());
        Self {
            connection: connection.into(),
            schema: schema.into(),
            table: table.into(),
            driver,
            columns,
            arrow_schema,
            dialect,
            max_rows: DEFAULT_MAX_ROWS,
            reservations: Mutex::new(Vec::new()),
        }
    }

    /// At most `max_rows` rows per scan: more is an error, not a partial
    /// table.
    pub fn with_max_rows(mut self, max_rows: usize) -> Self {
        self.max_rows = max_rows;
        self
    }
}

/// `CUBEJS_FEDERATION_MAX_ROWS` default.
pub const DEFAULT_MAX_ROWS: usize = 1_000_000;

/// `CUBEJS_FEDERATION_MAX_ROWS` from the process environment (default
/// 1000000; an unreadable or zero value is the default too).
pub fn max_rows_from_env() -> usize {
    std::env::var("CUBEJS_FEDERATION_MAX_ROWS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_MAX_ROWS)
}

impl fmt::Debug for SourceTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceTable")
            .field("connection", &self.connection)
            .field("schema", &self.schema)
            .field("table", &self.table)
            .field("columns", &self.columns)
            .finish()
    }
}

/// What a source database needs from the filter translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceDialect {
    /// Compares a date, timestamp or boolean column with `'2026-01-01'`,
    /// `'2026-01-01 00:00:00.000000'` and `TRUE`/`FALSE`.
    Typed,
    /// As `Typed`, with `DATE '…'` and `TIMESTAMP '…'`: Trino, Presto and
    /// Athena do not compare a timestamp with a varchar.
    TypedKeywords,
    /// Any other database (SQLite compares dates stored as text, MSSQL has
    /// no `TRUE`, Oracle reads `'…'` by `NLS_DATE_FORMAT`, an unknown type
    /// may do anything): date, timestamp and boolean filters stay in
    /// DataFusion.
    Untyped,
}

impl SourceDialect {
    /// Dialect of `driver`, from its configured `CUBEJS_DB_TYPE`.
    pub fn of(driver: &dyn Driver) -> Self {
        match driver.config().data_source.db_type.as_deref() {
            Some(
                "postgres" | "redshift" | "materialize" | "questdb" | "crate" | "cratedb"
                | "clickhouse" | "sofiadb" | "mysql" | "mysqlauroraserverless" | "mongobi" | "snowflake"
                | "bigquery" | "duckdb" | "databricks" | "databricks-jdbc",
            ) => Self::Typed,
            Some("trino" | "prestodb" | "athena") => Self::TypedKeywords,
            _ => Self::Untyped,
        }
    }
}

/// SQL sent to the source for a scan: the `columns` (or `1`), the
/// translatable `filters` ANDed together, and `limit` through
/// `wrap_query_with_limit`.
pub fn pushdown_sql(
    driver: &dyn Driver,
    schema: &str,
    table: &str,
    columns: &[&str],
    filters: &[Expr],
    limit: Option<usize>,
) -> String {
    let dialect = SourceDialect::of(driver);
    let q = |s: &str| driver.quote_identifier(s);
    let select = if columns.is_empty() {
        "1".to_string()
    } else {
        columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ")
    };
    let from = if schema.is_empty() {
        q(table)
    } else {
        format!("{}.{}", q(schema), q(table))
    };
    let mut sql = format!("SELECT {select} FROM {from}");
    let conjunction = filters
        .iter()
        .filter(|f| translatable(f, dialect))
        .cloned()
        .reduce(Expr::and);
    if let Some(filter) = conjunction {
        if let Some(text) = render(&filter, &Cx::new(&q, dialect)) {
            sql.push_str(" WHERE ");
            sql.push_str(&text);
        }
    }
    match limit {
        Some(n) => driver.wrap_query_with_limit(&sql, n as u64),
        None => sql,
    }
}

/// Whether `expr` translates to plain SQL for a `dialect` source.
pub fn translatable(expr: &Expr, dialect: SourceDialect) -> bool {
    filter_pushdown(expr, dialect) != TableProviderFilterPushDown::Unsupported
}

/// How far `expr` can be pushed to a `dialect` source:
/// - `Unsupported` when it does not translate;
/// - `Inexact` when it compares strings, as collations (MySQL's and MSSQL's
///   defaults) may ignore case and trailing spaces, so the source can return
///   a superset that DataFusion filters again; only positive `=`, `IN` and
///   `LIKE` do (under `NOT`, `<>`, `NOT IN`, `NOT LIKE`, `<`, `<=`, `>`,
///   `>=` or `BETWEEN` such a collation drops rows DataFusion would keep, so
///   those string filters do not translate);
/// - `Exact` otherwise.
pub fn filter_pushdown(expr: &Expr, dialect: SourceDialect) -> TableProviderFilterPushDown {
    let quote = |s: &str| crate::sql::quote_identifier(s);
    let cx = Cx::new(&quote, dialect);
    match render(expr, &cx) {
        None => TableProviderFilterPushDown::Unsupported,
        Some(_) if cx.strings.get() => TableProviderFilterPushDown::Inexact,
        Some(_) => TableProviderFilterPushDown::Exact,
    }
}

/// Rendering context: identifier quoting, dialect, whether a string
/// literal was rendered, and whether one may be here.
struct Cx<'a> {
    q: &'a dyn Fn(&str) -> String,
    dialect: SourceDialect,
    strings: Cell<bool>,
    /// Under a negation or an ordering: no string literal.
    no_strings: Cell<bool>,
}

impl<'a> Cx<'a> {
    fn new(q: &'a dyn Fn(&str) -> String, dialect: SourceDialect) -> Self {
        Self {
            q,
            dialect,
            strings: Cell::new(false),
            no_strings: Cell::new(false),
        }
    }

    /// `f` with string literals refused.
    fn without_strings<T>(&self, f: impl FnOnce() -> T) -> T {
        let before = self.no_strings.replace(true);
        let out = f();
        self.no_strings.set(before);
        out
    }
}

/// SQL text of a filter, or `None` when it does not translate.
fn render(expr: &Expr, cx: &Cx) -> Option<String> {
    match expr {
        Expr::BinaryExpr(BinaryExpr { left, op, right }) => match op {
            Operator::And | Operator::Or => Some(format!(
                "({} {} {})",
                render(left, cx)?,
                if *op == Operator::And { "AND" } else { "OR" },
                render(right, cx)?
            )),
            _ => {
                let op = match op {
                    Operator::Eq => "=",
                    Operator::NotEq => "<>",
                    Operator::Lt => "<",
                    Operator::LtEq => "<=",
                    Operator::Gt => ">",
                    Operator::GtEq => ">=",
                    _ => return None,
                };
                let value = |e: &Expr| {
                    if op == "=" {
                        literal(e, cx)
                    } else {
                        cx.without_strings(|| literal(e, cx))
                    }
                };
                let (l, r) = match (column(left, cx), column(right, cx)) {
                    (Some(c), None) => (c, value(right)?),
                    (None, Some(c)) => (value(left)?, c),
                    _ => return None,
                };
                Some(format!("{l} {op} {r}"))
            }
        },
        Expr::Not(inner) => Some(format!(
            "NOT ({})",
            cx.without_strings(|| render(inner, cx))?
        )),
        Expr::IsNull(inner) => Some(format!("{} IS NULL", column(inner, cx)?)),
        Expr::IsNotNull(inner) => Some(format!("{} IS NOT NULL", column(inner, cx)?)),
        Expr::InList(InList {
            expr,
            list,
            negated,
        }) if !list.is_empty() => {
            let c = column(expr, cx)?;
            let values = || {
                list.iter()
                    .map(|v| literal(v, cx))
                    .collect::<Option<Vec<_>>>()
            };
            let values = if *negated {
                cx.without_strings(values)?
            } else {
                values()?
            };
            let not = if *negated { "NOT " } else { "" };
            Some(format!("{c} {not}IN ({})", values.join(", ")))
        }
        Expr::Like(Like {
            negated,
            expr,
            pattern,
            escape_char: None,
            case_insensitive: false,
        }) => {
            let c = column(expr, cx)?;
            let p = match folded(pattern)? {
                // MSSQL reads `[…]` as a character class.
                ScalarValue::Utf8(Some(p))
                | ScalarValue::LargeUtf8(Some(p))
                | ScalarValue::Utf8View(Some(p))
                    if p.contains('[') =>
                {
                    return None
                }
                v @ (ScalarValue::Utf8(Some(_))
                | ScalarValue::LargeUtf8(Some(_))
                | ScalarValue::Utf8View(Some(_))) => {
                    if *negated {
                        cx.without_strings(|| scalar(&v, cx))?
                    } else {
                        scalar(&v, cx)?
                    }
                }
                _ => return None,
            };
            let not = if *negated { "NOT " } else { "" };
            Some(format!("{c} {not}LIKE {p}"))
        }
        Expr::Between(Between {
            expr,
            negated,
            low,
            high,
        }) => {
            let c = column(expr, cx)?;
            let not = if *negated { "NOT " } else { "" };
            let (low, high) = cx.without_strings(|| Some((literal(low, cx)?, literal(high, cx)?)))?;
            Some(format!("{c} {not}BETWEEN {low} AND {high}"))
        }
        _ => None,
    }
}

/// Quoted name of a column reference.
fn column(expr: &Expr, cx: &Cx) -> Option<String> {
    match expr {
        Expr::Column(c) => Some((cx.q)(&c.name)),
        _ => None,
    }
}

/// The value of a literal, folding casts of literals.
fn folded(expr: &Expr) -> Option<ScalarValue> {
    match expr {
        Expr::Literal(v, _) => Some(v.clone()),
        Expr::Cast(Cast { expr, field }) | Expr::TryCast(TryCast { expr, field }) => {
            folded(expr)?.cast_to(field.data_type()).ok()
        }
        _ => None,
    }
}

fn literal(expr: &Expr, cx: &Cx) -> Option<String> {
    scalar(&folded(expr)?, cx)
}

/// Inline SQL text of a value, or `None` when it has no portable form.
fn scalar(v: &ScalarValue, cx: &Cx) -> Option<String> {
    use ScalarValue as S;
    let typed = matches!(
        v,
        S::Boolean(_)
            | S::Date32(_)
            | S::Date64(_)
            | S::TimestampSecond(..)
            | S::TimestampMillisecond(..)
            | S::TimestampMicrosecond(..)
            | S::TimestampNanosecond(..)
    );
    if typed && cx.dialect == SourceDialect::Untyped {
        return None;
    }
    if v.is_null() {
        return Some("NULL".to_string());
    }
    let keyword = |k: &str| {
        if cx.dialect == SourceDialect::TypedKeywords {
            format!("{k} ")
        } else {
            String::new()
        }
    };
    let timestamp = |micros: i64| {
        DateTime::from_timestamp_micros(micros).map(|t| {
            format!(
                "{}'{}'",
                keyword("TIMESTAMP"),
                t.naive_utc().format("%Y-%m-%d %H:%M:%S%.6f")
            )
        })
    };
    let date = |days: i64| {
        NaiveDate::from_ymd_opt(1970, 1, 1)?
            .checked_add_signed(chrono::Duration::days(days))
            .map(|d| format!("{}'{}'", keyword("DATE"), d.format("%Y-%m-%d")))
    };
    match v {
        // Backslashes escape in MySQL and ClickHouse strings, not in
        // Postgres: such strings stay in DataFusion.
        S::Utf8(Some(_)) | S::LargeUtf8(Some(_)) | S::Utf8View(Some(_))
            if cx.no_strings.get() =>
        {
            None
        }
        S::Utf8(Some(s)) | S::LargeUtf8(Some(s)) | S::Utf8View(Some(s)) => {
            cx.strings.set(true);
            (!s.contains('\\')).then(|| format!("'{}'", s.replace('\'', "''")))
        }
        S::Boolean(Some(b)) => Some(if *b { "TRUE" } else { "FALSE" }.to_string()),
        S::Int8(Some(n)) => Some(n.to_string()),
        S::Int16(Some(n)) => Some(n.to_string()),
        S::Int32(Some(n)) => Some(n.to_string()),
        S::Int64(Some(n)) => Some(n.to_string()),
        S::UInt8(Some(n)) => Some(n.to_string()),
        S::UInt16(Some(n)) => Some(n.to_string()),
        S::UInt32(Some(n)) => Some(n.to_string()),
        S::UInt64(Some(n)) => Some(n.to_string()),
        S::Float32(Some(f)) => f.is_finite().then(|| f.to_string()),
        S::Float64(Some(f)) => f.is_finite().then(|| f.to_string()),
        S::Decimal128(Some(n), _, s) => Some(decimal(*n, *s)),
        S::Date32(Some(days)) => date(*days as i64),
        S::Date64(Some(ms)) if ms % 86_400_000 == 0 => date(ms / 86_400_000),
        S::TimestampSecond(Some(s), _) => timestamp(s.checked_mul(1_000_000)?),
        S::TimestampMillisecond(Some(ms), _) => timestamp(ms.checked_mul(1_000)?),
        S::TimestampMicrosecond(Some(us), _) => timestamp(*us),
        // Sub-microsecond precision does not survive `.ffffff`.
        S::TimestampNanosecond(Some(ns), _) if ns % 1_000 == 0 => timestamp(ns / 1_000),
        _ => None,
    }
}

/// Decimal `n * 10^-scale` without exponent.
fn decimal(n: i128, scale: i8) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.unsigned_abs().to_string();
    if scale <= 0 {
        if n == 0 {
            return "0".to_string();
        }
        return format!("{sign}{digits}{}", "0".repeat((-scale) as usize));
    }
    let scale = scale as usize;
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = digits.split_at(digits.len() - scale);
    format!("{sign}{int}.{frac}")
}

#[async_trait]
impl TableProvider for SourceTable {
    fn schema(&self) -> SchemaRef {
        self.arrow_schema.clone()
    }

    fn table_type(&self) -> TableType {
        TableType::Base
    }

    fn supports_filters_pushdown(
        &self,
        filters: &[&Expr],
    ) -> DfResult<Vec<TableProviderFilterPushDown>> {
        Ok(filters
            .iter()
            .map(|f| filter_pushdown(f, self.dialect))
            .collect())
    }

    async fn scan(
        &self,
        state: &dyn Session,
        projection: Option<&Vec<usize>>,
        filters: &[Expr],
        limit: Option<usize>,
    ) -> DfResult<Arc<dyn ExecutionPlan>> {
        let indices: Vec<usize> = match projection {
            Some(p) => p.clone(),
            None => (0..self.columns.len()).collect(),
        };
        let schema = Arc::new(self.arrow_schema.project(&indices)?);
        let names: Vec<&str> = indices
            .iter()
            .map(|&i| self.columns[i].name.as_str())
            .collect();
        // Without a smaller pushed limit, one row past `max_rows` tells a
        // table over it.
        let (limit, guarded) = match limit {
            Some(n) if n <= self.max_rows => (n, false),
            _ => (self.max_rows.saturating_add(1), true),
        };
        let sql = pushdown_sql(
            self.driver.as_ref(),
            &self.schema,
            &self.table,
            &names,
            filters,
            Some(limit),
        );
        let fail = |e: &dyn fmt::Display| {
            DataFusionError::External(
                format!(
                    "Federação: a conexão {} falhou ao ler {}.{}: {e}",
                    self.connection, self.schema, self.table
                )
                .into(),
            )
        };
        let result = self
            .driver
            .query(&sql, &[], &QueryOptions::default())
            .await
            .map_err(|e| fail(&e))?;
        if guarded && result.rows.len() > self.max_rows {
            return Err(DataFusionError::External(
                format!(
                    "Federação: a tabela {}.{} da conexão {} passou de {} linhas (CUBEJS_FEDERATION_MAX_ROWS)",
                    self.schema, self.table, self.connection, self.max_rows
                )
                .into(),
            ));
        }
        let batch = super::convert::to_batch(schema.clone(), &result.rows).map_err(|e| fail(&e))?;
        drop(result);
        // A table bigger than the pool fails here with `ResourcesExhausted`.
        let reservation = MemoryConsumer::new(format!(
            "federation scan {}.{}.{}",
            self.connection, self.schema, self.table
        ))
        .register(&state.runtime_env().memory_pool);
        reservation.try_grow(batch.get_array_memory_size())?;
        self.reservations
            .lock()
            .expect("reservations lock")
            .push(reservation);
        let plan = MemorySourceConfig::try_new_exec(&[vec![batch]], schema, None)?;
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DriverConfig;
    use crate::error::{DriverError, Result};
    use crate::factory::DriverFactory;
    use crate::types::{QueryOptions, QueryResult};
    use datafusion::arrow::datatypes::DataType;
    use datafusion::common::ScalarValue;
    use datafusion::logical_expr::{create_udf, lit, Volatility};
    use datafusion::prelude::{col, SessionContext};
    use serde_json::Value;
    use std::ops::Not;
    use std::sync::Mutex;

    const PG: SourceDialect = SourceDialect::Typed;

    /// `sql` as a scan sends it with no smaller limit pushed: one row past
    /// the default `CUBEJS_FEDERATION_MAX_ROWS`.
    fn guarded(sql: &str) -> String {
        crate::sql::wrap_query_with_limit(sql, DEFAULT_MAX_ROWS as u64 + 1)
    }

    /// Driver of type `postgres` recording the SQL it receives and answering
    /// canned rows, rows by SQL (`answer`), or failing with `fail`.
    struct FakeDriver {
        config: DriverConfig,
        queries: Mutex<Vec<(String, Vec<Value>)>>,
        responses: Mutex<Vec<QueryResult>>,
        fail: Option<String>,
        answer: Option<Box<dyn Fn(&str) -> QueryResult + Send + Sync>>,
    }

    impl FakeDriver {
        fn new(responses: Vec<QueryResult>) -> Self {
            Self::of_type("postgres", responses)
        }

        fn of_type(db_type: &str, responses: Vec<QueryResult>) -> Self {
            let mut config = DriverConfig::default();
            config.data_source.db_type = Some(db_type.to_string());
            Self {
                config,
                queries: Mutex::new(Vec::new()),
                responses: Mutex::new(responses),
                fail: None,
                answer: None,
            }
        }

        fn failing(message: &str) -> Self {
            Self {
                fail: Some(message.to_string()),
                ..Self::new(vec![])
            }
        }

        fn queries(&self) -> Vec<(String, Vec<Value>)> {
            self.queries.lock().unwrap().clone()
        }

        fn sql(&self) -> Vec<String> {
            self.queries().into_iter().map(|(s, _)| s).collect()
        }
    }

    #[async_trait]
    impl Driver for FakeDriver {
        fn config(&self) -> &DriverConfig {
            &self.config
        }

        async fn test_connection(&self) -> Result<()> {
            Ok(())
        }

        async fn query(
            &self,
            sql: &str,
            params: &[Value],
            _options: &QueryOptions,
        ) -> Result<QueryResult> {
            self.queries
                .lock()
                .unwrap()
                .push((sql.to_string(), params.to_vec()));
            if let Some(message) = &self.fail {
                return Err(DriverError::Database {
                    message: message.clone(),
                    code: None,
                });
            }
            if let Some(answer) = &self.answer {
                return Ok(answer(sql));
            }
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                Ok(QueryResult::default())
            } else {
                Ok(responses.remove(0))
            }
        }
    }

    fn columns() -> Vec<Column> {
        vec![
            Column::new("a", "text"),
            Column::new("b", "text"),
            Column::new("n", "int"),
        ]
    }

    fn context(driver: Arc<FakeDriver>) -> SessionContext {
        let ctx = SessionContext::new();
        let table = SourceTable::new("pg", "public", "t", driver, columns());
        ctx.register_table("t", Arc::new(table)).unwrap();
        ctx
    }

    async fn run(ctx: &SessionContext, sql: &str) -> DfResult<usize> {
        let batches = ctx.sql(sql).await?.collect().await?;
        Ok(batches.iter().map(|b| b.num_rows()).sum())
    }

    #[tokio::test]
    async fn only_used_columns_and_translatable_filters_reach_the_source() {
        let rows = QueryResult::new(
            vec![Column::new("a", "text"), Column::new("b", "text")],
            vec![vec![Value::from("hello"), Value::from("x")]],
        );
        let driver = Arc::new(FakeDriver::new(vec![rows]));
        let ctx = context(driver.clone());

        let n = run(&ctx, "SELECT a FROM t WHERE b = 'x' AND n > 3")
            .await
            .unwrap();

        assert_eq!(n, 1);
        // `b` is read too: string filters are Inexact and DataFusion
        // filters them again; `n > 3` is Exact and stays at the source.
        assert_eq!(
            driver.sql(),
            vec![guarded(
                r#"SELECT "a", "b" FROM "public"."t" WHERE ("b" = 'x' AND "n" > 3)"#
            )]
        );
        assert!(driver.queries()[0].1.is_empty());
    }

    #[tokio::test]
    async fn string_filters_are_filtered_again_in_datafusion() {
        // A case-insensitive collation answers 'X' to `b = 'x'`.
        let rows = QueryResult::new(
            vec![Column::new("b", "text")],
            vec![vec![Value::from("x")], vec![Value::from("X")]],
        );
        let driver = Arc::new(FakeDriver::new(vec![rows]));
        let ctx = context(driver.clone());

        let batches = ctx
            .sql("SELECT b FROM t WHERE b = 'x'")
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();

        let (_, rows) = super::super::convert::to_rows(&batches).unwrap();
        assert_eq!(rows, vec![vec![Value::from("x")]]);
        assert_eq!(
            driver.sql(),
            vec![guarded(r#"SELECT "b" FROM "public"."t" WHERE "b" = 'x'"#)]
        );

        use TableProviderFilterPushDown::{Exact, Inexact, Unsupported};
        // Only positive `=`, `IN` and `LIKE`: a superset is filtered again.
        for f in [
            col("b").eq(lit("x")),
            lit("x").eq(col("b")),
            col("b").like(lit("x%")),
            col("b").in_list(vec![lit("x"), lit("y")], false),
            col("n").gt(lit(3)).and(col("b").eq(lit("x"))),
            col("b").eq(lit("x")).or(col("n").gt(lit(3))),
        ] {
            assert_eq!(filter_pushdown(&f, PG), Inexact, "{f}");
        }
        // Negations and orderings of strings: a collation can drop rows.
        for f in [
            col("b").not_eq(lit("x")),
            col("b").lt(lit("x")),
            col("b").lt_eq(lit("x")),
            col("b").gt(lit("x")),
            lit("x").gt_eq(col("b")),
            col("b").not_like(lit("x%")),
            col("b").in_list(vec![lit("x"), lit("y")], true),
            col("b").between(lit("a"), lit("m")),
            col("b").not_between(lit("a"), lit("m")),
            col("b").eq(lit("x")).not(),
            col("b").eq(lit("x")).or(col("n").gt(lit(3))).not(),
            col("n").gt(lit(3)).and(col("b").not_eq(lit("x"))),
            // `[…]` is a character class in MSSQL.
            col("b").like(lit("x[a]%")),
        ] {
            assert_eq!(filter_pushdown(&f, PG), Unsupported, "{f}");
        }
        for f in [
            col("n").gt(lit(3)),
            col("n").in_list(vec![lit(1), lit(2)], true),
            col("b").is_null(),
            col("n").between(lit(1), lit(9)),
            col("n").not_eq(lit(3)),
            col("n").gt(lit(3)).not(),
            col("b").is_null().not(),
        ] {
            assert_eq!(filter_pushdown(&f, PG), Exact, "{f}");
        }
    }

    /// `b <> 'x'` on a case-insensitive source would drop `'X'`: the filter
    /// stays in DataFusion, whose answer is exact.
    #[tokio::test]
    async fn a_string_negation_is_not_pushed() {
        let rows = |values: &[&str]| {
            QueryResult::new(
                vec![Column::new("b", "text")],
                values.iter().map(|v| vec![Value::from(*v)]).collect(),
            )
        };
        let mut fake = FakeDriver::new(vec![]);
        // As a case-insensitive collation answers.
        fake.answer = Some(Box::new(move |sql: &str| {
            if sql.contains("<>") || sql.contains("NOT") {
                rows(&["y"])
            } else {
                rows(&["x", "X", "y"])
            }
        }));
        let driver = Arc::new(fake);
        let ctx = context(driver.clone());

        for sql in [
            "SELECT b FROM t WHERE b <> 'x' ORDER BY b",
            "SELECT b FROM t WHERE NOT (b = 'x') ORDER BY b",
            "SELECT b FROM t WHERE b NOT IN ('x') ORDER BY b",
        ] {
            let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
            let (_, got) = super::super::convert::to_rows(&batches).unwrap();
            assert_eq!(got, vec![vec![Value::from("X")], vec![Value::from("y")]], "{sql}");
        }
        for sent in driver.sql() {
            assert_eq!(sent, guarded(r#"SELECT "b" FROM "public"."t""#));
        }
    }

    #[test]
    fn literals_render_inline() {
        let d = FakeDriver::new(vec![]);
        let sql = |f: Expr| pushdown_sql(&d, "s", "t", &["a"], &[f], None);
        assert_eq!(
            sql(col("a").eq(lit("it's"))),
            r#"SELECT "a" FROM "s"."t" WHERE "a" = 'it''s'"#
        );
        assert_eq!(
            sql(col("a").eq(lit(true)).or(col("a").is_null())),
            r#"SELECT "a" FROM "s"."t" WHERE ("a" = TRUE OR "a" IS NULL)"#
        );
        assert_eq!(
            sql(col("a").in_list(vec![lit(1), lit(2.5)], false)),
            r#"SELECT "a" FROM "s"."t" WHERE "a" IN (1, 2.5)"#
        );
        assert_eq!(
            sql(col("a").between(lit(1), lit(9)).not()),
            r#"SELECT "a" FROM "s"."t" WHERE NOT ("a" BETWEEN 1 AND 9)"#
        );
        assert_eq!(
            sql(col("a").like(lit("x%"))),
            r#"SELECT "a" FROM "s"."t" WHERE "a" LIKE 'x%'"#
        );
        assert_eq!(
            sql(col("a").in_list(vec![lit(1), lit(2)], true)),
            r#"SELECT "a" FROM "s"."t" WHERE "a" NOT IN (1, 2)"#
        );
        assert_eq!(
            sql(col("a").eq(lit(ScalarValue::Date32(Some(20454))))),
            r#"SELECT "a" FROM "s"."t" WHERE "a" = '2026-01-01'"#
        );
        assert_eq!(
            sql(col("a").is_not_null()),
            r#"SELECT "a" FROM "s"."t" WHERE "a" IS NOT NULL"#
        );
        assert_eq!(
            sql(col("a").eq(lit(ScalarValue::Decimal128(Some(-1505), 10, 2)))),
            r#"SELECT "a" FROM "s"."t" WHERE "a" = -15.05"#
        );
    }

    /// 2026-01-01 00:00:00 UTC.
    const JAN_1_MICROS: i64 = 1_767_225_600_000_000;

    #[tokio::test]
    async fn timestamp_filters_are_pushed_for_each_quoting() {
        let ts = lit(ScalarValue::TimestampNanosecond(
            Some(JAN_1_MICROS * 1000),
            None,
        ));
        // `'2026-01-01'::timestamp` not yet folded by the simplifier.
        let cast = Expr::Cast(datafusion::logical_expr::Cast::new(
            Box::new(lit("2026-01-01")),
            DataType::Timestamp(datafusion::arrow::datatypes::TimeUnit::Microsecond, None),
        ));
        let date = lit(ScalarValue::Date32(Some(20454)));
        let drivers = [
            ("postgres", "\"d\""),
            ("clickhouse", "\"d\""),
            ("sqlite", "\"d\""),
            ("mysql", "`d`"),
        ];
        for (db_type, d) in drivers {
            // `CUBEJS_DB_TYPE` names the dialect, as in `DriverConfig::from_env`.
            let mut config = DriverConfig::default();
            config.data_source.db_type = Some(db_type.to_string());
            if db_type == "sqlite" {
                config.data_source.database = Some(":memory:".to_string());
            }
            let driver = DriverFactory::create(db_type, config).unwrap();
            let dialect = SourceDialect::of(driver.as_ref());
            let q = driver.quote_identifier("s");
            let t = driver.quote_identifier("t");
            for filter in [col("d").gt_eq(ts.clone()), col("d").gt_eq(cast.clone())] {
                let sql = pushdown_sql(driver.as_ref(), "s", "t", &["d"], &[filter.clone()], None);
                if db_type == "sqlite" {
                    // SQLite compares the stored text: '2026-01-01 00:00:00'
                    // sorts before '2026-01-01 00:00:00.000000'.
                    assert_eq!(dialect, SourceDialect::Untyped);
                    assert!(!translatable(&filter, dialect), "{filter}");
                    assert_eq!(sql, format!("SELECT {d} FROM {q}.{t}"));
                } else {
                    assert_eq!(dialect, SourceDialect::Typed, "{db_type}");
                    assert_eq!(
                        filter_pushdown(&filter, dialect),
                        TableProviderFilterPushDown::Exact
                    );
                    assert_eq!(
                        sql,
                        format!(
                            "SELECT {d} FROM {q}.{t} WHERE {d} >= '2026-01-01 00:00:00.000000'"
                        ),
                        "{db_type}"
                    );
                }
            }
            assert_eq!(
                translatable(&col("d").eq(date.clone()), dialect),
                db_type != "sqlite",
                "{db_type}"
            );
            driver.release().await.unwrap();
        }
    }

    /// Date, timestamp and boolean literals only reach the databases that
    /// compare them as standard SQL: MSSQL, Oracle and unknown types keep
    /// them in DataFusion.
    #[test]
    fn typed_literals_reach_only_known_dialects() {
        let ts = lit(ScalarValue::TimestampMicrosecond(Some(JAN_1_MICROS), None));
        let date = lit(ScalarValue::Date32(Some(20454)));
        let filters = [
            col("d").gt_eq(ts.clone()),
            col("d").eq(date.clone()),
            col("f").eq(lit(true)),
            col("f").eq(lit(false)).or(col("f").is_null()),
        ];
        let pushed = |db_type: &str| {
            let d = FakeDriver::of_type(db_type, vec![]);
            filters
                .iter()
                .map(|f| pushdown_sql(&d, "s", "t", &["d"], &[f.clone()], None))
                .collect::<Vec<_>>()
        };
        for db_type in ["mssql", "oracle", "sqlite", "vertica", "jdbc", "made_up"] {
            for sql in pushed(db_type) {
                assert_eq!(sql, r#"SELECT "d" FROM "s"."t""#, "{db_type}");
            }
            let d = FakeDriver::of_type(db_type, vec![]);
            assert_eq!(SourceDialect::of(&d), SourceDialect::Untyped, "{db_type}");
            // Numbers and strings still go.
            assert!(translatable(&col("n").gt(lit(3)), SourceDialect::of(&d)));
            assert!(translatable(&col("b").eq(lit("x")), SourceDialect::of(&d)));
        }
        let none = FakeDriver::of_type("x", vec![]);
        let mut config = DriverConfig::default();
        config.data_source.db_type = None;
        let none = FakeDriver { config, ..none };
        assert_eq!(SourceDialect::of(&none), SourceDialect::Untyped);
        for db_type in ["postgres", "clickhouse", "mysql", "snowflake", "bigquery", "databricks-jdbc"] {
            assert_eq!(
                pushed(db_type),
                vec![
                    r#"SELECT "d" FROM "s"."t" WHERE "d" >= '2026-01-01 00:00:00.000000'"#,
                    r#"SELECT "d" FROM "s"."t" WHERE "d" = '2026-01-01'"#,
                    r#"SELECT "d" FROM "s"."t" WHERE "f" = TRUE"#,
                    r#"SELECT "d" FROM "s"."t" WHERE ("f" = FALSE OR "f" IS NULL)"#,
                ],
                "{db_type}"
            );
        }
        for db_type in ["trino", "prestodb", "athena"] {
            assert_eq!(
                pushed(db_type)[..2],
                [
                    r#"SELECT "d" FROM "s"."t" WHERE "d" >= TIMESTAMP '2026-01-01 00:00:00.000000'"#,
                    r#"SELECT "d" FROM "s"."t" WHERE "d" = DATE '2026-01-01'"#,
                ],
                "{db_type}"
            );
        }
    }

    #[tokio::test]
    async fn a_table_over_max_rows_is_a_clear_error() {
        let rows = |n: usize| {
            QueryResult::new(
                vec![Column::new("a", "text")],
                (0..n).map(|i| vec![Value::from(i.to_string())]).collect(),
            )
        };
        let ctx_with = |driver: Arc<FakeDriver>| {
            let ctx = SessionContext::new();
            let table =
                SourceTable::new("pg", "public", "t", driver, columns()).with_max_rows(3);
            ctx.register_table("t", Arc::new(table)).unwrap();
            ctx
        };
        let limited = |sql: &str, n: u64| crate::sql::wrap_query_with_limit(sql, n);
        let message = "Federação: a tabela public.t da conexão pg passou de 3 linhas \
                       (CUBEJS_FEDERATION_MAX_ROWS)";

        // 4 rows back for LIMIT 4: over the limit.
        let driver = Arc::new(FakeDriver::new(vec![rows(4), rows(4)]));
        let ctx = ctx_with(driver.clone());
        for sql in ["SELECT a FROM t", "SELECT a FROM t LIMIT 10"] {
            match run(&ctx, sql).await.unwrap_err().find_root() {
                DataFusionError::External(e) => assert_eq!(e.to_string(), message, "{sql}"),
                other => panic!("expected an External error, got {other:?}"),
            }
        }
        assert_eq!(
            driver.sql(),
            vec![limited(r#"SELECT "a" FROM "public"."t""#, 4); 2]
        );

        // 3 rows: all of the table.
        let driver = Arc::new(FakeDriver::new(vec![rows(3)]));
        assert_eq!(run(&ctx_with(driver.clone()), "SELECT a FROM t").await.unwrap(), 3);
        assert_eq!(driver.sql(), vec![limited(r#"SELECT "a" FROM "public"."t""#, 4)]);

        // A smaller pushed limit is the one sent, with no check past it.
        let driver = Arc::new(FakeDriver::new(vec![rows(2)]));
        assert_eq!(
            run(&ctx_with(driver.clone()), "SELECT a FROM t LIMIT 2")
                .await
                .unwrap(),
            2
        );
        assert_eq!(driver.sql(), vec![limited(r#"SELECT "a" FROM "public"."t""#, 2)]);
    }

    #[test]
    fn functions_stay_in_datafusion() {
        let upper = create_udf(
            "upper",
            vec![DataType::Utf8],
            DataType::Utf8,
            Volatility::Immutable,
            Arc::new(|args| Ok(args[0].clone())),
        );
        let filter = upper.call(vec![col("b")]).eq(lit("X"));
        assert!(!translatable(&filter, PG));
        // Neither is arithmetic, a column against a column, nor a backslash
        // string (escaping differs between databases).
        assert!(!translatable(&(col("n") + lit(1)).gt(lit(3)), PG));
        assert!(!translatable(&col("a").eq(col("b")), PG));
        assert!(!translatable(&col("a").eq(lit("a\\b")), PG));
        assert!(!translatable(&col("a").ilike(lit("x%")), PG));
        // One untranslatable side makes the whole AND/OR untranslatable.
        assert!(!translatable(
            &col("a").eq(lit("x")).and(filter.clone()),
            PG
        ));

        let driver = Arc::new(FakeDriver::new(vec![]));
        let table = SourceTable::new("pg", "public", "t", driver, columns());
        let string = col("b").eq(lit("x"));
        let number = col("n").gt(lit(3));
        assert_eq!(
            table
                .supports_filters_pushdown(&[&filter, &string, &number])
                .unwrap(),
            vec![
                TableProviderFilterPushDown::Unsupported,
                TableProviderFilterPushDown::Inexact,
                TableProviderFilterPushDown::Exact
            ]
        );
    }

    #[tokio::test]
    async fn a_limit_is_pushed_only_without_remaining_filters() {
        let d = FakeDriver::new(vec![]);
        assert_eq!(
            pushdown_sql(&d, "s", "t", &["a"], &[], Some(5)),
            d.wrap_query_with_limit(r#"SELECT "a" FROM "s"."t""#, 5)
        );

        let driver = Arc::new(FakeDriver::new(vec![]));
        let ctx = context(driver.clone());
        run(&ctx, "SELECT a FROM t WHERE n > 3 LIMIT 5")
            .await
            .unwrap();
        // An Inexact (string) filter stays above the scan too.
        run(&ctx, "SELECT a FROM t WHERE b = 'x' LIMIT 5")
            .await
            .unwrap();
        run(&ctx, "SELECT a FROM t WHERE n + 1 > 3 LIMIT 5")
            .await
            .unwrap();
        assert_eq!(
            driver.sql(),
            vec![
                d.wrap_query_with_limit(r#"SELECT "a" FROM "public"."t" WHERE "n" > 3"#, 5),
                guarded(r#"SELECT "a", "b" FROM "public"."t" WHERE "b" = 'x'"#),
                guarded(r#"SELECT "a", "n" FROM "public"."t""#),
            ]
        );
    }

    #[test]
    fn sqlite_tables_without_schema_have_no_prefix() {
        let d = FakeDriver::new(vec![]);
        assert_eq!(
            pushdown_sql(&d, "", "t", &["a", "b"], &[], None),
            r#"SELECT "a", "b" FROM "t""#
        );
        assert_eq!(
            pushdown_sql(&d, "", "t", &[], &[], None),
            r#"SELECT 1 FROM "t""#
        );
    }

    #[tokio::test]
    async fn a_failing_source_names_connection_and_table() {
        let driver = Arc::new(FakeDriver::failing(
            "relation \"fibercable\" does not exist",
        ));
        let ctx = SessionContext::new();
        let table = SourceTable::new("bossa", "dfos", "fibercable", driver, columns());
        ctx.register_table("t", Arc::new(table)).unwrap();

        let err = run(&ctx, "SELECT a FROM t").await.unwrap_err();

        match err.find_root() {
            DataFusionError::External(e) => assert_eq!(
                e.to_string(),
                "Federação: a conexão bossa falhou ao ler dfos.fibercable: \
                 relation \"fibercable\" does not exist"
            ),
            other => panic!("expected an External error, got {other:?}"),
        }
    }
}
