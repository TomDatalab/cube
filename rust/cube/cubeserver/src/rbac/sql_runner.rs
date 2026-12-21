//! The SQL runner of the connections: one `SELECT` written by the user, run
//! on a connection with the user's RBAC applied to every table it reads.
//!
//! The role restrictions ([`super::restrictions`]) are written on the cubes'
//! members; a table is reached through the cubes over it (`sql_table`). So,
//! for anyone but a platform admin:
//!
//! * every table the statement reads must be the table of a cube on that
//!   connection; anything else (another table, a system catalog, a table
//!   function) is refused, never passed through;
//! * each such table is replaced by a subquery over the cube's own table that
//!   selects only the columns the user may see (those of its dimensions and
//!   measures written as a plain column, less every column a blocked member
//!   reads) and keeps only the rows their row filters allow (`WHERE`);
//! * the statement may only call functions of a known, data-free list, so
//!   nothing reads around the subqueries (`query_to_xml`, `dblink`, `url()`);
//! * anything that cannot be decided (a member whose SQL is not a plain
//!   column, a template the model leaves in a table name) refuses the table.
//!
//! The statement is parsed, checked and rewritten as a syntax tree, and the
//! text sent to the database must parse back to that same tree. Filter values
//! go in last, escaped as the drivers escape them, in place of markers no
//! user statement may contain.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

use cubeplanner::Dialect;
use sqlparser::ast::{
    Expr, LimitClause, ObjectNamePart, Query, SetExpr, Statement, TableFactor, Value, Visit,
    VisitMut, Visitor, VisitorMut,
};
use sqlparser::dialect as sp;
use sqlparser::parser::Parser;

use super::dependencies::MemberGraph;
use super::restrictions::{Effective, RowOperator};
use crate::error::ApiError;
use crate::planner_adapter::ModeledTable;

/// Rows a statement answers when it asks for none, and at most.
pub const DEFAULT_LIMIT: u64 = 1_000;
pub const MAX_LIMIT: u64 = 10_000;

/// The prefix of the markers the rewrite puts in place of filter values and
/// of the aliases it adds: a user statement containing it is refused.
const MARK: &str = "__cube_rbac_";

/// Functions a restricted statement may call: aggregates, window functions
/// and scalar functions of the common dialects that compute on their
/// arguments only. Anything else is refused.
const FUNCTIONS: &[&str] = &[
    // aggregates
    "count", "sum", "avg", "min", "max", "stddev", "stddev_pop", "stddev_samp", "variance",
    "var_pop", "var_samp", "median", "percentile_cont", "percentile_disc", "mode", "string_agg",
    "array_agg", "group_concat", "listagg", "any_value", "approx_count_distinct",
    "count_distinct", "bool_and", "bool_or", "every", "uniq", "uniqexact", "quantile",
    "argmax", "argmin", "groupuniqarray", "grouparray",
    // window functions
    "row_number", "rank", "dense_rank", "percent_rank", "cume_dist", "ntile", "lag", "lead",
    "first_value", "last_value", "nth_value",
    // numbers
    "abs", "ceil", "ceiling", "floor", "round", "trunc", "truncate", "sign", "sqrt", "power",
    "pow", "exp", "ln", "log", "log10", "log2", "mod", "div",
    // strings
    "lower", "upper", "length", "char_length", "character_length", "octet_length", "trim",
    "ltrim", "rtrim", "btrim", "substring", "substr", "left", "right", "lpad", "rpad",
    "replace", "concat", "concat_ws", "position", "strpos", "split_part", "reverse", "repeat",
    "initcap", "starts_with", "ends_with", "regexp_replace", "regexp_match", "regexp_like",
    "md5", "tostring", "lowerutf8", "upperutf8",
    // conditionals and conversions
    "coalesce", "nullif", "greatest", "least", "ifnull", "isnull", "nvl", "if", "iif",
    "to_char", "to_number", "to_date", "to_timestamp", "toint32", "toint64", "touint32",
    "touint64", "tofloat64", "todecimal64", "tonullable", "assumenotnull",
    // dates
    "now", "current_date", "current_timestamp", "date_trunc", "date_part", "datediff",
    "date_diff", "dateadd", "date_add", "date_sub", "age", "make_date", "date", "year",
    "month", "day", "hour", "minute", "second", "quarter", "week", "dayofweek", "dayofmonth",
    "dayofyear", "toyear", "tomonth", "todayofmonth", "todayofweek", "tohour", "tominute",
    "todate", "todatetime", "tostartofday", "tostartofweek", "tostartofmonth",
    "tostartofquarter", "tostartofyear", "tostartofhour", "tostartofminute", "formatdatetime",
    "todayofyear", "toquarter",
    // arrays
    "array_length", "cardinality", "length",
];

/// The parser dialect of a planner dialect, `None` for the connections the
/// runner does not support yet.
fn parser_dialect(dialect: Dialect) -> Option<Box<dyn sp::Dialect>> {
    Some(match dialect {
        Dialect::Postgres | Dialect::Crate | Dialect::QuestDb | Dialect::Vertica => {
            Box::new(sp::PostgreSqlDialect {})
        }
        Dialect::Redshift => Box::new(sp::RedshiftSqlDialect {}),
        Dialect::MySql | Dialect::CubeStore | Dialect::MongoBi => Box::new(sp::MySqlDialect {}),
        Dialect::ClickHouse => Box::new(sp::ClickHouseDialect {}),
        Dialect::BigQuery => Box::new(sp::BigQueryDialect {}),
        Dialect::Snowflake => Box::new(sp::SnowflakeDialect {}),
        Dialect::Databricks => Box::new(sp::DatabricksDialect {}),
        Dialect::Hive => Box::new(sp::HiveDialect {}),
        Dialect::DuckDb => Box::new(sp::DuckDbDialect {}),
        Dialect::Sqlite => Box::new(sp::SQLiteDialect {}),
        Dialect::Presto | Dialect::Trino => Box::new(sp::GenericDialect {}),
        _ => return None,
    })
}

/// Whether a backslash escapes inside a string literal of the dialect: the
/// text of a statement could then read differently on the database than it
/// parsed here, so backslashes are refused there.
fn backslash_escapes(dialect: Dialect) -> bool {
    matches!(
        dialect,
        Dialect::MySql
            | Dialect::CubeStore
            | Dialect::MongoBi
            | Dialect::ClickHouse
            | Dialect::BigQuery
            | Dialect::Snowflake
            | Dialect::Databricks
            | Dialect::Hive
            | Dialect::Redshift
    )
}

/// A string literal of `value` as the drivers write one (`escape.rs`).
/// Values with a backslash or a control character never get here.
fn literal(dialect: Dialect, value: &str) -> String {
    let rules = match dialect {
        // no doubled quote in a literal: the backslash escapes it
        Dialect::BigQuery | Dialect::Databricks | Dialect::Hive => cubedriver::escape::SPARK,
        _ => cubedriver::escape::ANSI,
    };
    cubedriver::escape::escape_string(rules, value)
}

/// What one modeled table shows a user.
#[derive(Debug, Clone, PartialEq)]
pub struct TableView {
    /// The table as the model writes it (`public.orders`).
    pub sql_table: String,
    /// Its name parts, lower-cased, to match the statement's references.
    key: Vec<String>,
    /// The cubes over it.
    pub cubes: Vec<String>,
    /// The cube `sql` its rows are read through, when a cube reads it so.
    source: Option<String>,
    /// What may be read of it, or why nothing may.
    pub access: Result<Exposed, String>,
}

/// The columns and rows of a table a user may read.
#[derive(Debug, Clone, PartialEq)]
pub struct Exposed {
    /// Each column as the model writes it, in order.
    pub columns: Vec<String>,
    pub filters: Vec<Predicate>,
}

/// A row filter on one column.
#[derive(Debug, Clone, PartialEq)]
pub struct Predicate {
    pub column: String,
    pub operator: RowOperator,
    pub values: Vec<String>,
}

fn cube_of(member: &str) -> &str {
    member.split('.').next().unwrap_or(member)
}

/// A column name compared case-insensitively and without its quotes.
fn column_key(column: &str) -> String {
    column
        .trim_matches(|c| c == '"' || c == '`')
        .to_ascii_lowercase()
}

/// The SQL of a member without the references to its own table
/// (`{CUBE}.`, `${CUBE}.`, `{TABLE}.`, `{orders}.`).
fn unqualified(sql: &str, cube: &str) -> String {
    let mut out = sql.trim().to_string();
    // The `$` forms first: removing `{CUBE}.` would leave their `$` behind.
    for prefix in [
        "${CUBE}.".to_string(),
        "${TABLE}.".to_string(),
        format!("${{{cube}}}."),
        "{CUBE}.".to_string(),
        "{TABLE}.".to_string(),
        format!("{{{cube}}}."),
    ] {
        out = out.replace(&prefix, "");
    }
    out
}

/// The column a member's SQL is, when it is one plain column.
fn plain_column(sql: &str, cube: &str) -> Option<String> {
    let column = unqualified(sql, cube);
    let quoted = |q: char| {
        column.len() > 2
            && column.starts_with(q)
            && column.ends_with(q)
            && !column[1..column.len() - 1].contains(q)
    };
    let bare = column
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && column.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (bare || quoted('"') || quoted('`')).then_some(column)
}

/// Every column an expression member's SQL reads, `None` when that cannot
/// be told (another cube's member, a template, SQL that does not parse).
fn columns_read(sql: &str, cube: &str) -> Option<BTreeSet<String>> {
    let expr = unqualified(sql, cube);
    if expr.contains('{') {
        return None;
    }
    let parsed = Parser::new(&sp::GenericDialect {})
        .try_with_sql(&expr)
        .ok()?
        .parse_expr()
        .ok()?;
    let mut columns = BTreeSet::new();
    let _ = sqlparser::ast::visit_expressions(&parsed, |e| {
        match e {
            Expr::Identifier(ident) => {
                columns.insert(ident.value.to_ascii_lowercase());
            }
            Expr::CompoundIdentifier(parts) => {
                if let Some(last) = parts.last() {
                    columns.insert(last.value.to_ascii_lowercase());
                }
            }
            _ => {}
        }
        ControlFlow::<()>::Continue(())
    });
    Some(columns)
}

/// The name parts of `sql_table`, lower-cased, `None` when it is not a plain
/// name (a template, a subquery).
fn table_key(sql_table: &str, dialect: &dyn sp::Dialect) -> Option<Vec<String>> {
    if sql_table.contains('{') {
        return None;
    }
    let mut parser = Parser::new(dialect).try_with_sql(sql_table).ok()?;
    let name = parser.parse_object_name(false).ok()?;
    if parser.peek_token().token != sqlparser::tokenizer::Token::EOF {
        return None;
    }
    name.0
        .iter()
        .map(|part| match part {
            ObjectNamePart::Identifier(ident) => Some(ident.value.to_ascii_lowercase()),
            ObjectNamePart::Function(_) => None,
        })
        .collect()
}

/// What each table of `tables` (the cubes over one table of a connection)
/// shows: everything of their plain-column members for a platform admin
/// (`effective: None`), otherwise what the user's restrictions leave.
pub fn table_views(
    tables: &[&ModeledTable],
    dialect: Dialect,
    effective: Option<&Effective>,
    graph: &MemberGraph,
) -> Vec<TableView> {
    let Some(parser) = parser_dialect(dialect) else {
        return Vec::new();
    };
    let mut by_key: BTreeMap<Vec<String>, Vec<&ModeledTable>> = BTreeMap::new();
    for table in tables {
        if let Some(key) = table_key(&table.sql_table, parser.as_ref()) {
            by_key.entry(key).or_default().push(table);
        }
    }
    by_key
        .into_iter()
        .map(|(key, cubes)| TableView {
            sql_table: cubes[0].sql_table.clone(),
            key,
            cubes: cubes.iter().map(|t| t.cube.clone()).collect(),
            source: cubes.iter().find_map(|t| t.source.clone()),
            access: exposed(&cubes, effective, graph),
        })
        .collect()
}

fn exposed(
    cubes: &[&ModeledTable],
    effective: Option<&Effective>,
    graph: &MemberGraph,
) -> Result<Exposed, String> {
    let names: BTreeSet<&str> = cubes.iter().map(|t| t.cube.as_str()).collect();
    let table = &cubes[0].sql_table;
    let sql_of = |member: &str| -> Option<(&ModeledTable, &Option<String>)> {
        cubes.iter().find_map(|t| {
            t.dimensions
                .iter()
                .chain(&t.measures)
                .find(|(name, _)| name == member)
                .map(|(_, sql)| (*t, sql))
        })
    };

    // Every column a blocked member of these cubes reads.
    let mut blocked = BTreeSet::new();
    if let Some(effective) = effective {
        for member in &effective.blocked {
            let source = graph.source_member(member).unwrap_or(member);
            if !names.contains(cube_of(source)) {
                continue;
            }
            let Some((owner, sql)) = sql_of(source) else {
                // A segment, or a member the model no longer has: it reads
                // no column of its own.
                continue;
            };
            let Some(sql) = sql else { continue };
            match plain_column(sql, &owner.cube) {
                Some(column) => {
                    blocked.insert(column_key(&column));
                }
                None => match columns_read(sql, &owner.cube) {
                    Some(columns) => blocked.extend(columns),
                    None => {
                        return Err(format!(
                            "{table} is not available to you: the blocked member {member} is not written as columns of it"
                        ))
                    }
                },
            }
        }
    }

    let mut columns: BTreeMap<String, String> = BTreeMap::new();
    let mut order = Vec::new();
    for t in cubes {
        for (member, sql) in t.dimensions.iter().chain(&t.measures) {
            let Some(column) = sql.as_deref().and_then(|sql| plain_column(sql, &t.cube)) else {
                continue;
            };
            let key = column_key(&column);
            if blocked.contains(&key) || columns.contains_key(&key) {
                continue;
            }
            if effective.is_some_and(|e| e.blocked_dependency(graph, member).is_some()) {
                continue;
            }
            columns.insert(key.clone(), column);
            order.push(key);
        }
    }

    let mut filters = Vec::new();
    if let Some(effective) = effective {
        for filter in &effective.row_filters {
            let source = graph.source_member(&filter.member);
            let cube = cube_of(source.unwrap_or(&filter.member));
            if !names.contains(cube) {
                continue;
            }
            let Some(member) = source else {
                return Err(format!(
                    "a restriction of yours filters on {}, which the model no longer has",
                    filter.member
                ));
            };
            if !graph.is_dimension(member) {
                return Err(format!("your row filter on {} is not on a dimension", filter.member));
            }
            let column = sql_of(member)
                .and_then(|(owner, sql)| sql.as_deref().and_then(|sql| plain_column(sql, &owner.cube)))
                .ok_or_else(|| {
                    format!(
                        "{table} is not available to you: your row filter on {member} is not a column of it"
                    )
                })?;
            let values = match (&filter.values, &filter.attribute) {
                (Some(values), _) if !values.is_empty() => values.clone(),
                (None, Some(attribute)) => match effective.attributes.get(attribute) {
                    Some(values) if !values.is_empty() => values.clone(),
                    _ => {
                        return Err(format!(
                            "you have no {attribute} attribute, which {table} needs"
                        ))
                    }
                },
                _ => return Err(format!("a restriction of yours on {member} has no values")),
            };
            if values
                .iter()
                .any(|v| v.chars().any(|c| c == '\\' || c.is_control()))
            {
                return Err(format!(
                    "{table} is not available to you: a value of your row filter on {member} cannot be written in SQL"
                ));
            }
            filters.push(Predicate {
                column,
                operator: filter.operator,
                values,
            });
        }
    }

    if order.is_empty() {
        return Err(format!("no column of {table} is available to you"));
    }
    Ok(Exposed {
        columns: order.into_iter().map(|key| columns[&key].clone()).collect(),
        filters,
    })
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message.into())
}

fn denied(message: impl AsRef<str>) -> ApiError {
    ApiError::forbidden(format!("Permission denied: {}", message.as_ref()))
}

/// The checks on the statement as the user wrote it: a read-only query, no
/// parameters, and for a restricted user only the allowed functions and no
/// nested `WITH`.
struct Checks {
    restricted: bool,
    statements: usize,
}

impl Checks {
    fn set_expr(&self, body: &SetExpr) -> Result<(), ApiError> {
        match body {
            SetExpr::Select(select) => {
                if select.into.is_some() {
                    return Err(denied("SELECT INTO writes a table"));
                }
                Ok(())
            }
            SetExpr::Query(_) | SetExpr::Values(_) => Ok(()),
            SetExpr::SetOperation { left, right, .. } => {
                self.set_expr(left)?;
                self.set_expr(right)
            }
            SetExpr::Table(_) => Err(denied("TABLE reads a table outside of FROM; use SELECT")),
            _ => Err(denied("only a SELECT can run here")),
        }
    }
}

impl Visitor for Checks {
    type Break = ApiError;

    fn pre_visit_statement(&mut self, _statement: &Statement) -> ControlFlow<ApiError> {
        self.statements += 1;
        if self.statements > 1 {
            return ControlFlow::Break(denied("only a SELECT can run here"));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<ApiError> {
        if !query.locks.is_empty() {
            return ControlFlow::Break(denied("FOR UPDATE / FOR SHARE locks rows"));
        }
        if self.restricted
            && (query.with.is_some()
                || query.for_clause.is_some()
                || query.settings.is_some()
                || query.format_clause.is_some()
                || !query.pipe_operators.is_empty())
        {
            return ControlFlow::Break(denied(
                "WITH is allowed only at the start of the statement, and FOR, SETTINGS, FORMAT and pipes not at all",
            ));
        }
        match self.set_expr(&query.body) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }
    }

    fn pre_visit_value(&mut self, value: &sqlparser::ast::ValueWithSpan) -> ControlFlow<ApiError> {
        if matches!(value.value, Value::Placeholder(_)) {
            return ControlFlow::Break(bad("parameters ($1, ?) are not supported here"));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<ApiError> {
        if !self.restricted {
            return ControlFlow::Continue(());
        }
        if let Expr::Function(function) = expr {
            let name = match function.name.0.as_slice() {
                [ObjectNamePart::Identifier(ident)] => ident.value.to_ascii_lowercase(),
                _ => {
                    return ControlFlow::Break(denied(format!(
                        "the function {} is not allowed",
                        function.name
                    )))
                }
            };
            if !FUNCTIONS.contains(&name.as_str()) {
                return ControlFlow::Break(denied(format!("the function {name} is not allowed")));
            }
        }
        ControlFlow::Continue(())
    }
}

/// Replaces every table a statement reads with the subquery of what the
/// user may see of it.
struct Rewrite<'a> {
    parser: &'a dyn sp::Dialect,
    views: &'a [TableView],
    /// The CTE names in scope, as written (name and quotes).
    ctes: Vec<sqlparser::ast::Ident>,
    /// The filter values, by marker number.
    values: Vec<String>,
    /// The cube SQL tables are read through, by marker number.
    sources: Vec<String>,
    /// The tables read, as the model writes them.
    read: BTreeSet<String>,
}

impl Rewrite<'_> {
    fn view_of(&self, parts: &[String], written: &str) -> Result<&TableView, ApiError> {
        let matches: Vec<&TableView> = self
            .views
            .iter()
            .filter(|view| view.key.ends_with(parts))
            .collect();
        match matches.as_slice() {
            [] => Err(denied(format!(
                "the table {written} is not in the data model available to you on this connection"
            ))),
            [view] => Ok(view),
            _ => Err(bad(format!(
                "{written} names more than one table: qualify it with its schema"
            ))),
        }
    }

    /// `(SELECT <columns> FROM <table> WHERE <filters>)` for `view`, with
    /// markers in place of the filter values.
    fn subquery(&mut self, view: &TableView, exposed: &Exposed) -> Result<TableFactor, ApiError> {
        let mut conditions = Vec::new();
        for filter in &exposed.filters {
            let markers: Vec<String> = filter
                .values
                .iter()
                .map(|value| {
                    self.values.push(value.clone());
                    format!("{MARK}v{}", self.values.len() - 1)
                })
                .collect();
            let list = markers.join(", ");
            conditions.push(match filter.operator {
                RowOperator::Equals => format!("{} IN ({list})", filter.column),
                RowOperator::NotEquals => format!(
                    "({column} NOT IN ({list}) OR {column} IS NULL)",
                    column = filter.column
                ),
            });
        }
        let filter = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        // A cube's own SQL (`SELECT * FROM t FINAL`) goes in last, as the
        // values do: the parser does not know all of it.
        let from = match &view.source {
            Some(source) => {
                self.sources.push(source.clone());
                format!("{MARK}s{}", self.sources.len() - 1)
            }
            None => view.sql_table.clone(),
        };
        let sql = format!(
            "SELECT 1 FROM (SELECT {} FROM {from} AS {MARK}t{filter}) AS {MARK}a",
            exposed.columns.join(", "),
        );
        let wrong = || {
            tracing::error!(table = %view.sql_table, "the SQL runner could not write the subquery of a table");
            denied(format!("{} cannot be read here", view.sql_table))
        };
        let statement = Parser::parse_sql(self.parser, &sql)
            .map_err(|_| wrong())?
            .into_iter()
            .next()
            .ok_or_else(wrong)?;
        let Statement::Query(query) = statement else {
            return Err(wrong());
        };
        let SetExpr::Select(select) = *query.body else {
            return Err(wrong());
        };
        select
            .from
            .into_iter()
            .next()
            .map(|from| from.relation)
            .ok_or_else(wrong)
    }

    fn table(&mut self, factor: &mut TableFactor) -> Result<(), ApiError> {
        let TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            version,
            partitions,
            json_path,
            sample,
            index_hints,
            ..
        } = factor
        else {
            return match factor {
                TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => Ok(()),
                _ => Err(denied("only tables and subqueries can be read here")),
            };
        };
        if args.is_some() {
            return Err(denied(format!("the table function {name} is not allowed")));
        }
        if !with_hints.is_empty()
            || version.is_some()
            || !partitions.is_empty()
            || json_path.is_some()
            || sample.is_some()
            || !index_hints.is_empty()
        {
            return Err(denied(format!("{name} is read with options that are not allowed")));
        }
        let mut parts = Vec::new();
        for part in &name.0 {
            match part {
                ObjectNamePart::Identifier(ident) => parts.push(ident.value.to_ascii_lowercase()),
                ObjectNamePart::Function(_) => {
                    return Err(denied(format!("the table {name} is not allowed")))
                }
            }
        }
        // A CTE only when it is written exactly as one: a name that differs
        // only in case or quotes may be the table itself on the database.
        if let [ObjectNamePart::Identifier(ident)] = name.0.as_slice() {
            if self.ctes.iter().any(|cte| *cte == *ident) {
                return Ok(());
            }
            if self
                .ctes
                .iter()
                .any(|cte| cte.value.eq_ignore_ascii_case(&ident.value))
            {
                return Err(bad(format!(
                    "{ident} is written unlike the CTE of the same name: write it exactly as the CTE"
                )));
            }
        }
        let written = name.to_string();
        let view = self.view_of(&parts, &written)?.clone();
        let exposed = view
            .access
            .clone()
            .map_err(|reason| denied(reason))?;
        self.read.insert(view.sql_table.clone());
        let mut derived = self.subquery(&view, &exposed)?;
        // The subquery answers to the name the statement reads the table by.
        let alias = alias.clone().or_else(|| {
            let last = match name.0.last()? {
                ObjectNamePart::Identifier(ident) => ident.clone(),
                ObjectNamePart::Function(_) => return None,
            };
            Some(sqlparser::ast::TableAlias {
                explicit: true,
                name: last,
                columns: Vec::new(),
                at: None,
            })
        });
        if let TableFactor::Derived { alias: slot, .. } = &mut derived {
            *slot = alias;
        }
        *factor = derived;
        Ok(())
    }
}

impl VisitorMut for Rewrite<'_> {
    type Break = ApiError;

    // After the children: the subquery put in place is never visited again.
    fn post_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<ApiError> {
        match self.table(factor) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }
    }
}

/// A statement ready to run, and the modeled tables it reads.
#[derive(Debug)]
pub struct Rewritten {
    pub sql: String,
    pub tables: Vec<String>,
}

/// `text` with each `<MARK><kind><index>` that `with` knows replaced, in
/// one pass: what goes in is never read for markers again. The statement
/// checked holds no marker the user wrote (they are refused).
fn fill(text: &str, with: impl Fn(char, usize) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        let after = &rest[at + MARK.len()..];
        let mut chars = after.chars();
        let kind = chars.next();
        let digits: String = chars.take_while(char::is_ascii_digit).collect();
        let filled = kind
            .zip(digits.parse::<usize>().ok())
            .and_then(|(kind, index)| with(kind, index));
        match filled {
            Some(filled) => {
                out.push_str(&filled);
                rest = &after[1 + digits.len()..];
            }
            None => {
                out.push_str(MARK);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn into_result(flow: ControlFlow<ApiError>) -> Result<(), ApiError> {
    match flow {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(e) => Err(e),
    }
}

/// `limit` rows at most: the statement's own LIMIT when it is a number
/// below it, `limit` otherwise.
fn cap(query: &mut Query, limit: u64) {
    let own = match &query.limit_clause {
        Some(LimitClause::LimitOffset {
            limit: Some(Expr::Value(value)),
            ..
        }) => match &value.value {
            Value::Number(n, _) => n.parse::<u64>().ok(),
            _ => None,
        },
        _ => None,
    };
    if own.is_some_and(|own| own <= limit) {
        return;
    }
    let number = Expr::value(Value::Number(limit.to_string(), false));
    match &mut query.limit_clause {
        Some(LimitClause::LimitOffset { limit: slot, .. }) => *slot = Some(number),
        Some(LimitClause::OffsetCommaLimit { limit: slot, .. }) => *slot = number,
        None => {
            query.limit_clause = Some(LimitClause::LimitOffset {
                limit: Some(number),
                offset: None,
                limit_by: Vec::new(),
            })
        }
    }
}

/// What a statement does: reads (one query, run through the caller's rules)
/// or anything else, which no rule can filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementKind {
    Read,
    /// Needs `sql_write` on the workspace. `confirm`: it removes or changes
    /// data or structure (DROP, DELETE, UPDATE, ALTER, TRUNCATE, ...), so it
    /// runs only once the caller confirmed it; INSERT, CREATE and the
    /// statements that only look (EXPLAIN, SHOW, DESCRIBE) run as they are.
    Write { keyword: String, confirm: bool },
}

/// The first words of the statements that run without a confirmation.
const NO_CONFIRM: [&str; 8] = ["INSERT", "CREATE", "EXPLAIN", "SHOW", "DESCRIBE", "DESC", "USE", "PRAGMA"];
/// The first words of a read: when one does not parse, the parser's error stands.
const READS: [&str; 5] = ["SELECT", "WITH", "VALUES", "TABLE", "FROM"];
/// The words between CREATE, DROP or ALTER and what they act on.
const MODIFIERS: [&str; 10] = ["OR", "REPLACE", "TEMPORARY", "TEMP", "IF", "NOT", "EXISTS", "UNIQUE", "MATERIALIZED", "GLOBAL"];

/// The statement's name: its first word, and for CREATE, DROP and ALTER what
/// they act on (CREATE VIEW, DROP TABLE).
fn statement_keyword(text: &str) -> String {
    let mut words = text
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase());
    let first = words.next().unwrap_or_default();
    if matches!(first.as_str(), "CREATE" | "DROP" | "ALTER") {
        if let Some(object) = words.find(|w| !MODIFIERS.contains(&w.as_str())) {
            if object.chars().all(|c| c.is_ascii_alphabetic()) {
                return format!("{first} {object}");
            }
        }
    }
    first
}

fn write_kind(keyword: String) -> StatementKind {
    let first = keyword.split(' ').next().unwrap_or_default();
    let confirm = !NO_CONFIRM.contains(&first);
    StatementKind::Write { keyword, confirm }
}

/// The text of `sql` without the comments before its first word.
fn without_leading_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(line) = rest.strip_prefix("--") {
            rest = line.split_once('\n').map_or("", |(_, after)| after).trim_start();
        } else if let Some(block) = rest.strip_prefix("/*") {
            rest = block.split_once("*/").map_or("", |(_, after)| after).trim_start();
        } else {
            return rest;
        }
    }
}

/// Whether `sql` reads or writes, and which statement it is; one statement only.
/// A statement the parser cannot read is known by its first word: a write the
/// database may well run (ClickHouse's ALTER ... DELETE, OPTIMIZE), a read
/// whose parse error stands.
pub fn classify(sql: &str, dialect: Dialect) -> Result<StatementKind, ApiError> {
    let parser = parser_dialect(dialect).unwrap_or_else(|| Box::new(sp::GenericDialect {}));
    match Parser::parse_sql(parser.as_ref(), sql) {
        Ok(statements) => {
            let [statement] = statements.as_slice() else {
                return Err(bad("write one statement"));
            };
            if let Statement::Query(query) = statement {
                return Ok(match &*query.body {
                    SetExpr::Insert(s) | SetExpr::Update(s) | SetExpr::Delete(s) | SetExpr::Merge(s) => {
                        write_kind(statement_keyword(&s.to_string()))
                    }
                    _ => StatementKind::Read,
                });
            }
            Ok(write_kind(statement_keyword(&statement.to_string())))
        }
        Err(e) => {
            let text = without_leading_comments(sql);
            let keyword = statement_keyword(text);
            let first = keyword.split(' ').next().unwrap_or_default();
            if first.is_empty() || READS.contains(&first) || !first.chars().all(|c| c.is_ascii_alphabetic()) {
                return Err(bad(e.to_string()));
            }
            // Without a parse, a semicolon but the last means another statement.
            if text.trim_end().trim_end_matches(';').contains(';') {
                return Err(bad("write one statement"));
            }
            Ok(write_kind(first.to_string()))
        }
    }
}

/// Checks and rewrites `sql` for a connection planned in `dialect`.
/// `views: None` is a platform admin: the statement runs on any table, only
/// checked to be one read-only query and capped to `limit` rows.
pub fn rewrite(
    sql: &str,
    dialect: Dialect,
    views: Option<&[TableView]>,
    limit: u64,
) -> Result<Rewritten, ApiError> {
    let parser = parser_dialect(dialect).ok_or_else(|| {
        bad(format!(
            "Running SQL is not supported yet on connections of the {} dialect",
            dialect.as_str()
        ))
    })?;
    if sql.to_ascii_lowercase().contains(MARK) {
        return Err(bad(format!("{MARK} is reserved")));
    }
    if backslash_escapes(dialect) && sql.contains('\\') {
        return Err(bad("backslashes are not supported in SQL on this connection"));
    }
    let mut statements = Parser::parse_sql(parser.as_ref(), sql).map_err(|e| bad(e.to_string()))?;
    if statements.len() != 1 {
        return Err(bad("write one statement"));
    }
    let mut statement = statements.remove(0);
    let Statement::Query(query) = &mut statement else {
        return Err(denied("only a SELECT can run here"));
    };

    let mut values = Vec::new();
    let mut sources = Vec::new();
    let mut read = BTreeSet::new();
    match views {
        None => into_result(Visit::visit(&statement, &mut Checks {
            restricted: false,
            statements: 0,
        }))?,
        Some(views) => {
            let with = query.with.take();
            if with.as_ref().is_some_and(|with| with.recursive) {
                return Err(denied("WITH RECURSIVE is not allowed"));
            }
            if let Some(with) = &with {
                for cte in &with.cte_tables {
                    into_result(Visit::visit(&*cte.query, &mut Checks {
                        restricted: true,
                        statements: 1,
                    }))?;
                }
            }
            into_result(Visit::visit(&statement, &mut Checks {
                restricted: true,
                statements: 0,
            }))?;
            let Statement::Query(query) = &mut statement else {
                unreachable!("checked above")
            };

            let mut rewrite = Rewrite {
                parser: parser.as_ref(),
                views,
                ctes: Vec::new(),
                values: Vec::new(),
                sources: Vec::new(),
                read: BTreeSet::new(),
            };
            let mut with = with;
            if let Some(with) = &mut with {
                // A CTE sees the ones before it; the statement sees them all.
                for cte in &mut with.cte_tables {
                    into_result(VisitMut::visit(&mut *cte.query, &mut rewrite))?;
                    rewrite.ctes.push(cte.alias.name.clone());
                }
            }
            into_result(VisitMut::visit(&mut **query, &mut rewrite))?;
            query.with = with;
            values = rewrite.values;
            sources = rewrite.sources;
            read = rewrite.read;
        }
    }

    let Statement::Query(query) = &mut statement else {
        unreachable!("checked above")
    };
    cap(query, limit);

    // What runs must be what was checked.
    let text = statement.to_string();
    let reparsed = Parser::parse_sql(parser.as_ref(), &text).map_err(|e| {
        tracing::error!(error = %e, "the SQL runner wrote a statement it cannot parse back");
        denied("this statement cannot be run safely")
    })?;
    if reparsed.len() != 1 || reparsed[0] != statement {
        tracing::error!("the SQL runner wrote a statement that parses back differently");
        return Err(denied("this statement cannot be run safely"));
    }

    Ok(Rewritten {
        sql: fill(&text, |kind, index| match kind {
            'v' => values.get(index).map(|value| literal(dialect, value)),
            's' => sources.get(index).map(|source| format!("({source})")),
            _ => None,
        }),
        tables: read.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rbac::restrictions::{Attributes, Restrictions, RowFilter};

    fn table(cube: &str, sql_table: &str, dims: &[(&str, &str)], measures: &[(&str, Option<&str>)]) -> ModeledTable {
        ModeledTable {
            cube: cube.to_string(),
            data_source: "default".to_string(),
            sql_table: sql_table.to_string(),
            source: None,
            dimensions: dims
                .iter()
                .map(|(n, s)| (format!("{cube}.{n}"), Some(s.to_string())))
                .collect(),
            measures: measures
                .iter()
                .map(|(n, s)| (format!("{cube}.{n}"), s.map(str::to_string)))
                .collect(),
        }
    }

    fn graph() -> MemberGraph {
        let yaml = r#"
cubes:
  - name: orders
    sql_table: public.orders
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: "{CUBE}.region"
        type: string
      - name: secret
        sql: secret
        type: string
      - name: margin
        sql: "{CUBE}.price - {CUBE}.cost"
        type: number
      - name: price
        sql: price
        type: number
    measures:
      - name: count
        type: count
      - name: total
        sql: amount
        type: sum
"#;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m.yml"), yaml).unwrap();
        let model = cubemodel::ModelLoader::with_context(Default::default())
            .load_dir_with(dir.path())
            .unwrap();
        MemberGraph::build(&model)
    }

    fn orders() -> ModeledTable {
        table(
            "orders",
            "public.orders",
            &[
                ("id", "id"),
                ("region", "{CUBE}.region"),
                ("secret", "secret"),
                ("margin", "{CUBE}.price - {CUBE}.cost"),
                ("price", "price"),
            ],
            &[("count", None), ("total", Some("amount"))],
        )
    }

    fn effective(restrictions: Restrictions, attributes: Attributes) -> Effective {
        Effective::combine([&restrictions], attributes)
    }

    fn run(sql: &str, effective: Option<&Effective>) -> Result<Rewritten, ApiError> {
        let orders = orders();
        let views = table_views(&[&orders], Dialect::Postgres, effective, &graph());
        rewrite(sql, Dialect::Postgres, effective.map(|_| views.as_slice()), 100)
    }

    fn restricted() -> Effective {
        effective(
            Restrictions {
                row_filters: vec![RowFilter {
                    member: "orders.region".into(),
                    operator: RowOperator::Equals,
                    attribute: Some("region".into()),
                    values: None,
                }],
                blocked_members: vec!["orders.secret".into()],
            },
            Attributes::from([("region".to_string(), vec!["south".to_string(), "o'ne".to_string()])]),
        )
    }

    #[test]
    fn a_table_becomes_the_subquery_of_what_the_user_may_see() {
        let e = restricted();
        let out = run("SELECT region, count(*) FROM orders GROUP BY region", Some(&e)).unwrap();
        assert_eq!(
            out.sql,
            "SELECT region, count(*) FROM (SELECT id, region, price, amount FROM public.orders AS __cube_rbac_t WHERE region IN ('south', 'o''ne')) AS orders GROUP BY region LIMIT 100"
        );
        assert_eq!(out.tables, vec!["public.orders".to_string()]);
    }

    #[test]
    fn a_blocked_column_is_not_there_and_neither_is_what_reads_it() {
        let e = restricted();
        let out = run("SELECT * FROM public.orders o", Some(&e)).unwrap();
        assert!(!out.sql.contains("secret"));
        // margin reads price and cost: blocking margin hides price too
        let e = effective(
            Restrictions {
                row_filters: vec![],
                blocked_members: vec!["orders.margin".into()],
            },
            Attributes::new(),
        );
        let out = run("SELECT * FROM orders", Some(&e)).unwrap();
        assert!(out.sql.contains("SELECT id, region, secret, amount FROM"), "{}", out.sql);
    }

    #[test]
    fn tables_outside_the_model_and_tricks_around_it_are_refused() {
        let e = restricted();
        for sql in [
            "SELECT * FROM public.customers",
            "SELECT * FROM pg_catalog.pg_user",
            "SELECT query_to_xml('select * from public.orders', true, true, '')",
            "SELECT * FROM generate_series(1, 3)",
            "SELECT * FROM orders FOR UPDATE",
            "TABLE orders",
            "DELETE FROM orders",
            "SELECT 1; SELECT 2",
            "WITH RECURSIVE r AS (SELECT 1) SELECT * FROM r",
            "WITH secret AS (SELECT * FROM secret) SELECT * FROM secret",
            "SELECT * INTO copy FROM orders",
            "SELECT * FROM orders WHERE id = $1",
            "SELECT '__cube_rbac_v0' FROM orders",
            "WITH x AS (DELETE FROM orders RETURNING *) SELECT * FROM x",
            "WITH \"Orders\" AS (SELECT 1 AS id) SELECT * FROM orders",
            "SELECT * FROM orders WHERE id IN (SELECT * FROM (WITH s AS (SELECT 1) SELECT * FROM s) q)",
        ] {
            assert!(run(sql, Some(&e)).is_err(), "{sql} ran");
        }
    }

    #[test]
    fn ctes_and_subqueries_read_the_restricted_table_too() {
        let e = restricted();
        let out = run(
            "WITH o AS (SELECT region FROM orders) SELECT * FROM o WHERE region IN (SELECT region FROM orders)",
            Some(&e),
        )
        .unwrap();
        assert_eq!(out.sql.matches("WHERE region IN ('south'").count(), 2, "{}", out.sql);
    }

    #[test]
    fn a_missing_attribute_refuses_the_table() {
        let e = effective(
            Restrictions {
                row_filters: vec![RowFilter {
                    member: "orders.region".into(),
                    operator: RowOperator::NotEquals,
                    attribute: Some("region".into()),
                    values: None,
                }],
                blocked_members: vec![],
            },
            Attributes::new(),
        );
        let err = run("SELECT * FROM orders", Some(&e)).unwrap_err();
        assert!(format!("{err:?}").contains("no region attribute"));
    }

    #[test]
    fn not_equals_keeps_the_nulls() {
        let e = effective(
            Restrictions {
                row_filters: vec![RowFilter {
                    member: "orders.region".into(),
                    operator: RowOperator::NotEquals,
                    attribute: None,
                    values: Some(vec!["north".into()]),
                }],
                blocked_members: vec![],
            },
            Attributes::new(),
        );
        let out = run("SELECT id FROM orders LIMIT 5", Some(&e)).unwrap();
        assert!(out.sql.contains("WHERE (region NOT IN ('north') OR region IS NULL)"), "{}", out.sql);
        assert!(out.sql.ends_with("LIMIT 5"));
    }

    #[test]
    fn a_platform_admin_reads_any_table_but_only_reads() {
        let out = run("SELECT * FROM public.customers LIMIT 100000", None).unwrap();
        assert_eq!(out.sql, "SELECT * FROM public.customers LIMIT 100");
        assert!(run("DROP TABLE orders", None).is_err());
        assert!(run("SELECT 1; DROP TABLE orders", None).is_err());
    }

    #[test]
    fn a_cube_over_its_table_with_final_is_read_through_its_own_sql() {
        // `sql: SELECT * FROM `dfos`.`orders` FINAL`, as ClickHouse models write
        let mut orders = orders();
        orders.sql_table = "`dfos`.`orders`".to_string();
        orders.source = Some("SELECT * FROM `dfos`.`orders` FINAL".to_string());
        let e = restricted();
        let views = table_views(&[&orders], Dialect::ClickHouse, Some(&e), &graph());
        let out = rewrite(
            "SELECT region FROM dfos.orders",
            Dialect::ClickHouse,
            Some(&views),
            10,
        )
        .unwrap();
        assert_eq!(
            out.sql,
            "SELECT region FROM (SELECT id, region, price, amount FROM \
             (SELECT * FROM `dfos`.`orders` FINAL) AS __cube_rbac_t \
             WHERE region IN ('south', 'o''ne')) AS orders LIMIT 10"
        );
        assert_eq!(out.tables, vec!["`dfos`.`orders`".to_string()]);
    }

    #[test]
    fn markers_are_filled_once() {
        let filled = fill("a __cube_rbac_v0 b __cube_rbac_s1 __cube_rbac_t", |kind, i| match (kind, i) {
            ('v', 0) => Some("'__cube_rbac_s1'".to_string()),
            ('s', 1) => Some("(T)".to_string()),
            _ => None,
        });
        assert_eq!(filled, "a '__cube_rbac_s1' b (T) __cube_rbac_t");
    }

    #[test]
    fn only_a_whole_table_counts_as_a_cube_table() {
        use crate::planner_adapter::whole_table_of;
        assert_eq!(whole_table_of("SELECT * FROM `dfos`.`x` FINAL").as_deref(), Some("`dfos`.`x`"));
        assert_eq!(whole_table_of(" select * from public.orders ; ").as_deref(), Some("public.orders"));
        for sql in [
            "SELECT * FROM a WHERE x = 1",
            "SELECT * FROM a JOIN b ON true",
            "SELECT id FROM a",
            "SELECT * FROM {other.sql()}",
            "SELECT * FROM a SAMPLE",
            "SELECT * FROM (SELECT 1)",
            "SELECT * FROM a,b",
        ] {
            assert_eq!(whole_table_of(sql), None, "{sql}");
        }
    }

    #[test]
    fn backslashes_are_refused_where_they_escape() {
        let orders = orders();
        let e = restricted();
        let views = table_views(&[&orders], Dialect::ClickHouse, Some(&e), &graph());
        assert!(rewrite("SELECT 'a\\' FROM orders", Dialect::ClickHouse, Some(&views), 10).is_err());
        assert!(rewrite("SELECT region FROM orders", Dialect::ClickHouse, Some(&views), 10).is_ok());
        // Redshift reads `\'` in a literal as a quote: 'a\' OR 1=1 --' would
        // end the literal elsewhere on the database than it did here.
        let redshift = table_views(&[&orders], Dialect::Redshift, Some(&e), &graph());
        assert!(rewrite("SELECT region FROM orders WHERE region = 'a\\' OR 1=1 --'", Dialect::Redshift, Some(&redshift), 10).is_err());
        assert!(rewrite("SELECT region FROM orders", Dialect::Redshift, Some(&redshift), 10).is_ok());
        // ClickHouse reads tables in places other dialects do not
        for sql in [
            "SELECT * FROM url('http://x/y.csv', CSV)",
            "SELECT * FROM remote('h', db.t)",
            "SELECT region FROM orders WHERE id IN secret",
            "SELECT dictGet('d', 'v', 1) FROM orders",
            "SELECT region FROM orders SETTINGS max_threads = 1",
            "SELECT region FROM orders FORMAT JSON",
        ] {
            assert!(
                rewrite(sql, Dialect::ClickHouse, Some(&views), 10).is_err(),
                "{sql} ran"
            );
        }
    }

    #[test]
    fn plain_columns_are_told_from_expressions() {
        assert_eq!(plain_column("{CUBE}.region", "o").as_deref(), Some("region"));
        assert_eq!(plain_column("${CUBE}.\"Region\"", "o").as_deref(), Some("\"Region\""));
        assert_eq!(plain_column("{o}.region", "o").as_deref(), Some("region"));
        assert_eq!(plain_column("price - cost", "o"), None);
        assert_eq!(plain_column("{other.x}", "o"), None);
        assert_eq!(
            columns_read("{CUBE}.price - {CUBE}.cost", "o").unwrap(),
            BTreeSet::from(["cost".to_string(), "price".to_string()])
        );
        assert_eq!(columns_read("{other.x} + 1", "o"), None);
    }

    fn kind(sql: &str) -> StatementKind {
        classify(sql, Dialect::Postgres).unwrap()
    }
    fn write(keyword: &str, confirm: bool) -> StatementKind {
        StatementKind::Write { keyword: keyword.to_string(), confirm }
    }

    #[test]
    fn a_select_reads_and_every_other_statement_writes() {
        assert_eq!(kind("SELECT 1"), StatementKind::Read);
        assert_eq!(kind("WITH t AS (SELECT 1) SELECT * FROM t"), StatementKind::Read);
        assert_eq!(kind("  -- a comment\n select * from orders;"), StatementKind::Read);
        // INSERT and CREATE run as they are; looking runs too.
        assert_eq!(kind("INSERT INTO orders (id) VALUES (1)"), write("INSERT", false));
        assert_eq!(kind("CREATE TABLE t (id int)"), write("CREATE TABLE", false));
        assert_eq!(kind("CREATE OR REPLACE VIEW v AS SELECT 1"), write("CREATE VIEW", false));
        assert_eq!(kind("CREATE INDEX i ON t (id)"), write("CREATE INDEX", false));
        assert_eq!(kind("EXPLAIN SELECT 1"), write("EXPLAIN", false));
        assert_eq!(kind("SHOW TABLES"), write("SHOW", false));
        // What removes or changes data or structure asks to be confirmed.
        assert_eq!(kind("DELETE FROM orders WHERE id = 1"), write("DELETE", true));
        assert_eq!(kind("UPDATE orders SET id = 2"), write("UPDATE", true));
        assert_eq!(kind("DROP TABLE orders"), write("DROP TABLE", true));
        assert_eq!(kind("DROP VIEW IF EXISTS v"), write("DROP VIEW", true));
        assert_eq!(kind("TRUNCATE TABLE orders"), write("TRUNCATE", true));
        assert_eq!(kind("ALTER TABLE orders ADD COLUMN x int"), write("ALTER TABLE", true));
        assert_eq!(kind("GRANT SELECT ON orders TO bob"), write("GRANT", true));
        // A CTE that deletes is a delete.
        assert_eq!(kind("WITH d AS (SELECT 1) DELETE FROM orders"), write("DELETE", true));
    }

    #[test]
    fn a_statement_the_parser_cannot_read_is_known_by_its_first_word() {
        // ClickHouse's ALTER ... DELETE is not in the parser: still a write, confirmed.
        assert_eq!(
            classify("ALTER TABLE t DELETE WHERE x = 1 SETTINGS mutations_sync = 2", Dialect::Postgres).unwrap(),
            write("ALTER", true)
        );
        assert_eq!(classify("OPTIMIZE TABLE t FINAL", Dialect::Postgres).unwrap(), write("OPTIMIZE", true));
        assert_eq!(classify("INSERT INTO t FORMAT JSONEachRow {}", Dialect::Postgres).unwrap(), write("INSERT", false));
        // A SELECT that does not parse is an error, as before.
        assert!(classify("SELECT * FROM (", Dialect::Postgres).is_err());
        assert!(classify("", Dialect::Postgres).is_err());
    }

    #[test]
    fn a_write_is_one_statement() {
        let err = classify("DELETE FROM a; DROP TABLE b", Dialect::Postgres).unwrap_err();
        assert!(err.body.error.contains("one statement"), "{}", err.body.error);
        // One the parser cannot read either.
        let err = classify("OPTIMIZE TABLE a; OPTIMIZE TABLE b", Dialect::Postgres).unwrap_err();
        assert!(err.body.error.contains("one statement"), "{}", err.body.error);
        // A final semicolon is fine.
        assert_eq!(classify("DROP TABLE a;", Dialect::Postgres).unwrap(), write("DROP TABLE", true));
    }
}
