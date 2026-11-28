//! A driver table as a DataFusion table, with column, filter and limit
//! pushdown: the source database receives only the columns the query uses,
//! the filters that translate to plain SQL and, when nothing stays above the
//! scan, the limit.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::catalog::{Session, TableProvider};
use datafusion::common::ScalarValue;
use datafusion::datasource::memory::MemorySourceConfig;
use datafusion::error::{DataFusionError, Result as DfResult};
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
        Self {
            connection: connection.into(),
            schema: schema.into(),
            table: table.into(),
            driver,
            columns,
            arrow_schema,
        }
    }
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
        .filter(|f| translatable(f))
        .cloned()
        .reduce(Expr::and);
    if let Some(filter) = conjunction {
        if let Some(text) = render(&filter, &q) {
            sql.push_str(" WHERE ");
            sql.push_str(&text);
        }
    }
    match limit {
        Some(n) => driver.wrap_query_with_limit(&sql, n as u64),
        None => sql,
    }
}

/// Whether `expr` translates to plain SQL for the source.
pub fn translatable(expr: &Expr) -> bool {
    render(expr, &crate::sql::quote_identifier).is_some()
}

/// SQL text of a filter, or `None` when it does not translate.
fn render(expr: &Expr, q: &dyn Fn(&str) -> String) -> Option<String> {
    match expr {
        Expr::BinaryExpr(BinaryExpr { left, op, right }) => match op {
            Operator::And | Operator::Or => Some(format!(
                "({} {} {})",
                render(left, q)?,
                if *op == Operator::And { "AND" } else { "OR" },
                render(right, q)?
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
                let (l, r) = match (column(left, q), column(right, q)) {
                    (Some(c), None) => (c, literal(right)?),
                    (None, Some(c)) => (literal(left)?, c),
                    _ => return None,
                };
                Some(format!("{l} {op} {r}"))
            }
        },
        Expr::Not(inner) => Some(format!("NOT ({})", render(inner, q)?)),
        Expr::IsNull(inner) => Some(format!("{} IS NULL", column(inner, q)?)),
        Expr::IsNotNull(inner) => Some(format!("{} IS NOT NULL", column(inner, q)?)),
        Expr::InList(InList {
            expr,
            list,
            negated,
        }) if !list.is_empty() => {
            let c = column(expr, q)?;
            let values = list.iter().map(literal).collect::<Option<Vec<_>>>()?;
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
            let c = column(expr, q)?;
            let p = match folded(pattern)? {
                v @ (ScalarValue::Utf8(Some(_))
                | ScalarValue::LargeUtf8(Some(_))
                | ScalarValue::Utf8View(Some(_))) => scalar(&v)?,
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
            let c = column(expr, q)?;
            let not = if *negated { "NOT " } else { "" };
            Some(format!(
                "{c} {not}BETWEEN {} AND {}",
                literal(low)?,
                literal(high)?
            ))
        }
        _ => None,
    }
}

/// Quoted name of a column reference.
fn column(expr: &Expr, q: &dyn Fn(&str) -> String) -> Option<String> {
    match expr {
        Expr::Column(c) => Some(q(&c.name)),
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

fn literal(expr: &Expr) -> Option<String> {
    scalar(&folded(expr)?)
}

/// Inline SQL text of a value, or `None` when it has no portable form.
fn scalar(v: &ScalarValue) -> Option<String> {
    use ScalarValue as S;
    if v.is_null() {
        return Some("NULL".to_string());
    }
    let timestamp = |micros: i64| {
        DateTime::from_timestamp_micros(micros)
            .map(|t| format!("'{}'", t.naive_utc().format("%Y-%m-%d %H:%M:%S%.6f")))
    };
    let date = |days: i64| {
        NaiveDate::from_ymd_opt(1970, 1, 1)?
            .checked_add_signed(chrono::Duration::days(days))
            .map(|d| format!("'{}'", d.format("%Y-%m-%d")))
    };
    match v {
        // Backslashes escape in MySQL and ClickHouse strings, not in
        // Postgres: such strings stay in DataFusion.
        S::Utf8(Some(s)) | S::LargeUtf8(Some(s)) | S::Utf8View(Some(s)) => {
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
            .map(|f| {
                if translatable(f) {
                    TableProviderFilterPushDown::Exact
                } else {
                    TableProviderFilterPushDown::Unsupported
                }
            })
            .collect())
    }

    async fn scan(
        &self,
        _state: &dyn Session,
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
        let sql = pushdown_sql(
            self.driver.as_ref(),
            &self.schema,
            &self.table,
            &names,
            filters,
            limit,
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
        let batch = super::convert::to_batch(schema.clone(), &result.rows).map_err(|e| fail(&e))?;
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

    /// Driver recording the SQL it receives and answering canned rows (or
    /// failing with `fail`).
    struct FakeDriver {
        config: DriverConfig,
        queries: Mutex<Vec<(String, Vec<Value>)>>,
        responses: Mutex<Vec<QueryResult>>,
        fail: Option<String>,
    }

    impl FakeDriver {
        fn new(responses: Vec<QueryResult>) -> Self {
            Self {
                config: DriverConfig::default(),
                queries: Mutex::new(Vec::new()),
                responses: Mutex::new(responses),
                fail: None,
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
            vec![Column::new("a", "text")],
            vec![vec![Value::from("hello")]],
        );
        let driver = Arc::new(FakeDriver::new(vec![rows]));
        let ctx = context(driver.clone());

        let n = run(&ctx, "SELECT a FROM t WHERE b = 'x' AND n > 3")
            .await
            .unwrap();

        assert_eq!(n, 1);
        assert_eq!(
            driver.sql(),
            vec![r#"SELECT "a" FROM "public"."t" WHERE ("b" = 'x' AND "n" > 3)"#]
        );
        assert!(driver.queries()[0].1.is_empty());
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
            sql(col("a").not_like(lit("x%"))),
            r#"SELECT "a" FROM "s"."t" WHERE "a" NOT LIKE 'x%'"#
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
        let mut sqlite = DriverConfig::default();
        sqlite.data_source.database = Some(":memory:".to_string());
        let drivers = [
            ("postgres", DriverConfig::default(), "\"d\""),
            ("clickhouse", DriverConfig::default(), "\"d\""),
            ("sqlite", sqlite, "\"d\""),
            ("mysql", DriverConfig::default(), "`d`"),
        ];
        for (db_type, config, d) in drivers {
            let driver = DriverFactory::create(db_type, config).unwrap();
            let q = driver.quote_identifier("s");
            let t = driver.quote_identifier("t");
            for filter in [col("d").gt_eq(ts.clone()), col("d").gt_eq(cast.clone())] {
                assert!(translatable(&filter), "{db_type}: {filter}");
                assert_eq!(
                    pushdown_sql(driver.as_ref(), "s", "t", &["d"], &[filter], None),
                    format!("SELECT {d} FROM {q}.{t} WHERE {d} >= '2026-01-01 00:00:00.000000'"),
                    "{db_type}"
                );
            }
            driver.release().await.unwrap();
        }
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
        assert!(!translatable(&filter));
        // Neither is arithmetic, a column against a column, nor a backslash
        // string (escaping differs between databases).
        assert!(!translatable(&(col("n") + lit(1)).gt(lit(3))));
        assert!(!translatable(&col("a").eq(col("b"))));
        assert!(!translatable(&col("a").eq(lit("a\\b"))));
        assert!(!translatable(&col("a").ilike(lit("x%"))));
        // One untranslatable side makes the whole AND/OR untranslatable.
        assert!(!translatable(&col("a").eq(lit("x")).and(filter.clone())));

        let driver = Arc::new(FakeDriver::new(vec![]));
        let table = SourceTable::new("pg", "public", "t", driver, columns());
        let ok = col("b").eq(lit("x"));
        assert_eq!(
            table.supports_filters_pushdown(&[&filter, &ok]).unwrap(),
            vec![
                TableProviderFilterPushDown::Unsupported,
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
        run(&ctx, "SELECT a FROM t WHERE b = 'x' LIMIT 5")
            .await
            .unwrap();
        run(&ctx, "SELECT a FROM t WHERE n + 1 > 3 LIMIT 5")
            .await
            .unwrap();
        assert_eq!(
            driver.sql(),
            vec![
                d.wrap_query_with_limit(r#"SELECT "a" FROM "public"."t" WHERE "b" = 'x'"#, 5),
                r#"SELECT "a", "n" FROM "public"."t""#.to_string(),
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

        assert!(
            err.to_string().contains(
                "Federação: a conexão bossa falhou ao ler dfos.fibercable: \
                 relation \"fibercable\" does not exist"
            ),
            "{err}"
        );
    }
}
