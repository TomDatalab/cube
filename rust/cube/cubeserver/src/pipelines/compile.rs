//! A transformation as DuckDB SQL: given the relations of its inputs and
//! their columns, the SELECT of each output port, and the checks that must
//! hold (data quality with `action: fail`). Pure: the engine runs it.

use std::collections::BTreeMap;

use serde_json::Value;

use super::definition::Node;

/// A column of a relation: its name and DuckDB type.
#[derive(Debug, Clone, PartialEq)]
pub struct Col {
    pub name: String,
    pub ty: String,
}

impl Col {
    pub fn new(name: &str, ty: &str) -> Col {
        Col { name: name.into(), ty: ty.into() }
    }
}

/// An input of a node: the relation to read and its columns.
#[derive(Debug, Clone)]
pub struct Input {
    pub relation: String,
    pub columns: Vec<Col>,
}

/// What a check counts: rows that break it; the run fails when any does.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub count_sql: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Compiled {
    /// The SELECT of each output port.
    pub outputs: Vec<(String, String)>,
    pub checks: Vec<Check>,
}

/// A DuckDB identifier, quoted.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A DuckDB string literal.
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A JSON value as a DuckDB literal: numbers and booleans as they are,
/// anything else as a string (DuckDB casts it to the column's type).
fn value_literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => literal(s),
        other => literal(&other.to_string()),
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("").trim()
}

fn list<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    v[key].as_array().map(|a| a.iter().collect()).unwrap_or_default()
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key)
        .into_iter()
        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

/// A value list for `in`: a JSON array, or text split on commas.
fn values_of(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        Value::String(text) => text
            .split(',')
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(|t| Value::String(t.to_string()))
            .collect(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

fn need(input: &Input, column: &str, what: &str) -> Result<String, String> {
    if input.columns.iter().any(|c| c.name == column) {
        Ok(ident(column))
    } else {
        Err(format!("{what}: no column {column} in its input"))
    }
}

/// `2 hours`, `15 minutes`: what `time_bucket` takes.
pub fn interval(text: &str) -> Result<String, String> {
    let text = text.trim().to_lowercase();
    let (n, unit) = text
        .split_once(' ')
        .map(|(n, u)| (n.trim(), u.trim()))
        .ok_or_else(|| format!("Interval {text}: write a number and a unit, like 15 minutes"))?;
    let n: u64 = n.parse().map_err(|_| format!("Interval {text}: write a number and a unit"))?;
    let unit = unit.trim_end_matches('s');
    if n == 0 || !["second", "minute", "hour", "day", "week", "month", "year"].contains(&unit) {
        return Err(format!("Interval {text}: use seconds, minutes, hours, days, weeks, months or years"));
    }
    Ok(format!("INTERVAL '{n} {unit}'"))
}

/// A DuckDB type for a conversion.
pub fn duck_type(ty: &str) -> Result<String, String> {
    let t = ty.trim().to_lowercase();
    let simple = match t.as_str() {
        "string" | "text" | "varchar" => "VARCHAR",
        "integer" | "int" => "INTEGER",
        "bigint" | "long" => "BIGINT",
        "double" | "float" | "number" => "DOUBLE",
        "boolean" | "bool" => "BOOLEAN",
        "date" => "DATE",
        "timestamp" | "datetime" => "TIMESTAMP",
        "time" => "TIME",
        "json" => "JSON",
        _ => "",
    };
    if !simple.is_empty() {
        return Ok(simple.into());
    }
    if let Some(args) = t.strip_prefix("decimal(").and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<&str> = args.split(',').map(str::trim).collect();
        if let [p, s] = parts.as_slice() {
            if let (Ok(p), Ok(s)) = (p.parse::<u8>(), s.parse::<u8>()) {
                if (1..=38).contains(&p) && s <= p {
                    return Ok(format!("DECIMAL({p},{s})"));
                }
            }
        }
    }
    Err(format!("Unknown type {ty}: use string, integer, bigint, double, decimal(p,s), boolean, date, timestamp, time or json"))
}

/// A rule of a filter as a condition.
fn rule(input: &Input, rule: &Value) -> Result<String, String> {
    let col = need(input, s(rule, "column"), "Filter")?;
    let v = &rule["value"];
    let op = s(rule, "op");
    Ok(match op {
        "=" | "!=" | ">" | ">=" | "<" | "<=" => {
            let op = if op == "!=" { "<>" } else { op };
            format!("{col} {op} {}", value_literal(v))
        }
        "contains" => format!("contains(CAST({col} AS VARCHAR), {})", literal(v.as_str().unwrap_or(&v.to_string()))),
        "starts_with" => format!("starts_with(CAST({col} AS VARCHAR), {})", literal(v.as_str().unwrap_or(&v.to_string()))),
        "ends_with" => format!("ends_with(CAST({col} AS VARCHAR), {})", literal(v.as_str().unwrap_or(&v.to_string()))),
        "regex" => format!("regexp_matches(CAST({col} AS VARCHAR), {})", literal(v.as_str().unwrap_or(""))),
        "in" | "not_in" => {
            let items = values_of(v);
            if items.is_empty() {
                return Err(format!("Filter: list the values of {}", s(rule, "column")));
            }
            let items: Vec<String> = items.iter().map(value_literal).collect();
            let not = if op == "not_in" { "NOT " } else { "" };
            format!("{col} {not}IN ({})", items.join(", "))
        }
        "is_null" => format!("{col} IS NULL"),
        "not_null" => format!("{col} IS NOT NULL"),
        "between" => {
            let items = values_of(v);
            let (lo, hi) = match items.as_slice() {
                [lo, hi] => (lo.clone(), hi.clone()),
                _ => (rule["min"].clone(), rule["max"].clone()),
            };
            if lo.is_null() || hi.is_null() {
                return Err(format!("Filter: give the two bounds of {}", s(rule, "column")));
            }
            format!("{col} BETWEEN {} AND {}", value_literal(&lo), value_literal(&hi))
        }
        other => return Err(format!("Filter: unknown operator {other}")),
    })
}

fn aggregate_expr(input: &Input, m: &Value, what: &str) -> Result<String, String> {
    let column = s(m, "column");
    let col = || need(input, column, what);
    let param = &m["param"];
    Ok(match s(m, "fn") {
        "count" if column.is_empty() || column == "*" => "count(*)".into(),
        "count" => format!("count({})", col()?),
        "count_distinct" => format!("count(DISTINCT {})", col()?),
        "sum" => format!("sum({})", col()?),
        "avg" | "mean" => format!("avg({})", col()?),
        "min" => format!("min({})", col()?),
        "max" => format!("max({})", col()?),
        "median" => format!("median({})", col()?),
        "stddev" => format!("stddev_samp({})", col()?),
        "variance" => format!("var_samp({})", col()?),
        "first" => format!("first({})", col()?),
        "last" => format!("last({})", col()?),
        "mode" => format!("mode({})", col()?),
        "percentile" => {
            let p = param.as_f64().or_else(|| param.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.5);
            let p = if p > 1.0 { p / 100.0 } else { p };
            if !(0.0..=1.0).contains(&p) {
                return Err(format!("{what}: a percentile is between 0 and 100"));
            }
            format!("quantile_cont({}, {p})", col()?)
        }
        "string_agg" => {
            let sep = param.as_str().unwrap_or(",");
            format!("string_agg(CAST({} AS VARCHAR), {})", col()?, literal(sep))
        }
        other => return Err(format!("{what}: unknown function {other}")),
    })
}

fn measure_name(m: &Value) -> String {
    let given = s(m, "as");
    if !given.is_empty() {
        return given.to_string();
    }
    let column = s(m, "column");
    match (s(m, "fn"), column) {
        ("count", "" | "*") => "count".into(),
        (f, c) => format!("{f}_{c}"),
    }
}

/// `GROUP BY` + measures, with an optional time bucket (also what a
/// streaming window is).
fn aggregate(input: &Input, c: &Value, what: &str, bucket: Option<(&str, String)>) -> Result<String, String> {
    let mut select = Vec::new();
    let mut group = Vec::new();
    if let Some((column, interval)) = &bucket {
        // a window without a time column buckets by arrival
        let column = if column.trim().is_empty() { "_received_at" } else { column };
        let col = need(input, column, what)?;
        select.push(format!("time_bucket({interval}, CAST({col} AS TIMESTAMP)) AS {}", ident("window_start")));
        select.push(format!("time_bucket({interval}, CAST({col} AS TIMESTAMP)) + {interval} AS {}", ident("window_end")));
        group.push("1".to_string());
        group.push("2".to_string());
    }
    for g in strings(c, "groupBy") {
        let col = need(input, &g, what)?;
        group.push(col.clone());
        select.push(col);
    }
    let measures = list(c, "measures");
    if measures.is_empty() {
        return Err(format!("{what}: add a measure"));
    }
    for m in measures {
        select.push(format!("{} AS {}", aggregate_expr(input, m, what)?, ident(&measure_name(m))));
    }
    let group_by = if group.is_empty() { String::new() } else { format!(" GROUP BY {}", group.join(", ")) };
    let order = if bucket.is_some() { " ORDER BY 1" } else { "" };
    Ok(format!("SELECT {} FROM {}{group_by}{order}", select.join(", "), input.relation))
}

fn over(input: &Input, c: &Value, what: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    let partition: Vec<String> = strings(c, "partitionBy").iter().map(|p| need(input, p, what)).collect::<Result<_, _>>()?;
    if !partition.is_empty() {
        parts.push(format!("PARTITION BY {}", partition.join(", ")));
    }
    let order = order_by(input, &list(c, "orderBy"), what)?;
    if !order.is_empty() {
        parts.push(format!("ORDER BY {order}"));
    }
    Ok(parts.join(" "))
}

fn order_by(input: &Input, keys: &[&Value], what: &str) -> Result<String, String> {
    let mut out = Vec::new();
    for k in keys {
        let (column, desc, nulls_first) = match k {
            Value::String(c) => (c.as_str(), false, false),
            _ => (s(k, "column"), k["desc"].as_bool().unwrap_or(false), k["nullsFirst"].as_bool().unwrap_or(false)),
        };
        let col = need(input, column, what)?;
        out.push(format!(
            "{col} {} NULLS {}",
            if desc { "DESC" } else { "ASC" },
            if nulls_first { "FIRST" } else { "LAST" }
        ));
    }
    Ok(out.join(", "))
}

/// Rejects anything but one SELECT-like statement in a SQL component.
fn checked_select(sql: &str) -> Result<String, String> {
    let sql = sql.trim().trim_end_matches(';').trim();
    let first = sql.split_whitespace().next().unwrap_or("").to_uppercase();
    if !["SELECT", "WITH", "FROM", "VALUES", "PIVOT", "UNPIVOT", "SUMMARIZE", "("].contains(&first.as_str()) && !first.starts_with('(') {
        return Err("SQL: write one SELECT".into());
    }
    if sql.contains(';') {
        return Err("SQL: write one statement".into());
    }
    Ok(sql.to_string())
}

/// The SQL of a transformation `node` over `inputs` (by port; a union has
/// several under `in`).
pub fn compile(node: &Node, inputs: &BTreeMap<String, Vec<Input>>) -> Result<Compiled, String> {
    let what = super::definition::display(node);
    let what = what.as_str();
    let c = &node.config;
    let one = |port: &str| -> Result<&Input, String> {
        inputs
            .get(port)
            .and_then(|v| v.first())
            .ok_or_else(|| format!("{what}: connect its input {port}"))
    };
    let single = |sql: String| Ok(Compiled { outputs: vec![("out".into(), sql)], checks: Vec::new() });
    match node.kind.as_str() {
        "transform.filter" => {
            let input = one("in")?;
            let condition = if s(c, "mode") == "sql" {
                format!("({})", s(c, "condition"))
            } else {
                let rules: Vec<String> = list(c, "rules").into_iter().map(|r| rule(input, r)).collect::<Result<_, _>>()?;
                if rules.is_empty() {
                    "TRUE".into()
                } else {
                    let joiner = if s(c, "match") == "any" { " OR " } else { " AND " };
                    format!("({})", rules.join(joiner))
                }
            };
            single(format!("SELECT * FROM {} WHERE {condition}", input.relation))
        }
        "transform.select" => {
            let input = one("in")?;
            let mut cols = Vec::new();
            for col in list(c, "columns") {
                let (name, alias, keep) = match col {
                    Value::String(n) => (n.as_str(), "", true),
                    _ => (s(col, "name"), s(col, "as"), col["keep"].as_bool().unwrap_or(true)),
                };
                if !keep {
                    continue;
                }
                let q = need(input, name, what)?;
                cols.push(if alias.is_empty() || alias == name { q } else { format!("{q} AS {}", ident(alias)) });
            }
            if cols.is_empty() {
                return Err(format!("{what}: keep at least one column"));
            }
            single(format!("SELECT {} FROM {}", cols.join(", "), input.relation))
        }
        "transform.derive" => {
            let input = one("in")?;
            let mut replace = Vec::new();
            let mut add = Vec::new();
            for col in list(c, "columns") {
                let name = s(col, "name");
                let expr = s(col, "expression");
                if name.is_empty() || expr.is_empty() {
                    return Err(format!("{what}: each column has a name and an expression"));
                }
                let item = format!("({expr}) AS {}", ident(name));
                if input.columns.iter().any(|c| c.name == name) {
                    replace.push(item);
                } else {
                    add.push(item);
                }
            }
            let star = if replace.is_empty() { "*".to_string() } else { format!("* REPLACE ({})", replace.join(", ")) };
            let extra = if add.is_empty() { String::new() } else { format!(", {}", add.join(", ")) };
            single(format!("SELECT {star}{extra} FROM {}", input.relation))
        }
        "transform.convert" => {
            let input = one("in")?;
            let strict = s(c, "onError") == "fail";
            let mut replace = Vec::new();
            for col in list(c, "columns") {
                let name = s(col, "name");
                let q = need(input, name, what)?;
                let ty = duck_type(s(col, "type")).map_err(|e| format!("{what}: {e}"))?;
                let format = s(col, "format");
                let expr = if !format.is_empty() && matches!(ty.as_str(), "DATE" | "TIMESTAMP" | "TIME") {
                    let f = if strict { "strptime" } else { "try_strptime" };
                    format!("CAST({f}(CAST({q} AS VARCHAR), {}) AS {ty})", literal(format))
                } else if strict {
                    format!("CAST({q} AS {ty})")
                } else {
                    format!("TRY_CAST({q} AS {ty})")
                };
                replace.push(format!("{expr} AS {q}"));
            }
            if replace.is_empty() {
                return Err(format!("{what}: pick a column to convert"));
            }
            single(format!("SELECT * REPLACE ({}) FROM {}", replace.join(", "), input.relation))
        }
        "transform.aggregate" => {
            let input = one("in")?;
            let bucket = match c["timeBucket"].as_object() {
                Some(b) if !s(&c["timeBucket"], "column").is_empty() => {
                    let _ = b;
                    Some((s(&c["timeBucket"], "column"), interval(s(&c["timeBucket"], "interval")).map_err(|e| format!("{what}: {e}"))?))
                }
                _ => None,
            };
            single(aggregate(input, c, what, bucket)?)
        }
        "stream.window" => {
            let input = one("in")?;
            let size = interval(s(c, "size")).map_err(|e| format!("{what}: {e}"))?;
            single(aggregate(input, c, what, Some((s(c, "timeColumn"), size)))?)
        }
        "transform.sort" => {
            let input = one("in")?;
            let keys = order_by(input, &list(c, "keys"), what)?;
            if keys.is_empty() {
                return Err(format!("{what}: add a sort key"));
            }
            single(format!("SELECT * FROM {} ORDER BY {keys}", input.relation))
        }
        "transform.distinct" => {
            let input = one("in")?;
            let keys: Vec<String> = strings(c, "columns").iter().map(|k| need(input, k, what)).collect::<Result<_, _>>()?;
            if keys.is_empty() {
                single(format!("SELECT DISTINCT * FROM {}", input.relation))
            } else {
                single(format!(
                    "SELECT * FROM {} QUALIFY row_number() OVER (PARTITION BY {}) = 1",
                    input.relation,
                    keys.join(", ")
                ))
            }
        }
        "transform.join" => {
            let (left, right) = (one("left")?, one("right")?);
            let kind = match s(c, "kind") {
                "" | "inner" => "INNER",
                "left" => "LEFT",
                "right" => "RIGHT",
                "full" => "FULL OUTER",
                "semi" => "SEMI",
                "anti" => "ANTI",
                other => return Err(format!("{what}: unknown join {other}")),
            };
            let mut on = Vec::new();
            let mut same_keys = Vec::new();
            for pair in list(c, "on") {
                let (l, r) = (s(pair, "left"), s(pair, "right"));
                need(left, l, what)?;
                need(right, r, what)?;
                on.push(format!("l.{} = r.{}", ident(l), ident(r)));
                if l == r {
                    same_keys.push(r.to_string());
                }
            }
            if on.is_empty() {
                return Err(format!("{what}: pick the key columns"));
            }
            let from = format!("{} AS l {kind} JOIN {} AS r ON {}", left.relation, right.relation, on.join(" AND "));
            if kind == "SEMI" || kind == "ANTI" {
                return single(format!("SELECT l.* FROM {from}"));
            }
            let mut select: Vec<String> = left
                .columns
                .iter()
                .map(|c| {
                    if (kind == "RIGHT" || kind == "FULL OUTER") && same_keys.contains(&c.name) {
                        format!("coalesce(l.{0}, r.{0}) AS {0}", ident(&c.name))
                    } else {
                        format!("l.{}", ident(&c.name))
                    }
                })
                .collect();
            for col in &right.columns {
                if same_keys.contains(&col.name) {
                    continue;
                }
                if left.columns.iter().any(|l| l.name == col.name) {
                    select.push(format!("r.{} AS {}", ident(&col.name), ident(&format!("right_{}", col.name))));
                } else {
                    select.push(format!("r.{}", ident(&col.name)));
                }
            }
            single(format!("SELECT {} FROM {from}", select.join(", ")))
        }
        "transform.union" => {
            let all = inputs.get("in").cloned().unwrap_or_default();
            if all.is_empty() {
                return Err(format!("{what}: connect its inputs"));
            }
            let by_name = c["byName"].as_bool().unwrap_or(true);
            let op = match (c["distinct"].as_bool().unwrap_or(false), by_name) {
                (false, true) => " UNION ALL BY NAME ",
                (false, false) => " UNION ALL ",
                (true, true) => " UNION BY NAME ",
                (true, false) => " UNION ",
            };
            let parts: Vec<String> = all.iter().map(|i| format!("SELECT * FROM {}", i.relation)).collect();
            single(parts.join(op))
        }
        "transform.split" => {
            let input = one("in")?;
            let mut outputs = Vec::new();
            let mut before: Vec<String> = Vec::new();
            for b in list(c, "branches") {
                let cond = format!("coalesce(({}), FALSE)", s(b, "condition"));
                let not_before = if before.is_empty() { String::new() } else { format!(" AND NOT ({})", before.join(" OR ")) };
                outputs.push((s(b, "name").to_string(), format!("SELECT * FROM {} WHERE {cond}{not_before}", input.relation)));
                before.push(cond);
            }
            let default = if before.is_empty() {
                format!("SELECT * FROM {}", input.relation)
            } else {
                format!("SELECT * FROM {} WHERE NOT ({})", input.relation, before.join(" OR "))
            };
            outputs.push(("default".into(), default));
            Ok(Compiled { outputs, checks: Vec::new() })
        }
        "transform.pivot" => {
            let input = one("in")?;
            let column = need(input, s(c, "column"), what)?;
            let value = need(input, s(c, "value"), what)?;
            let f = match s(c, "fn") {
                "" => "sum",
                f @ ("sum" | "avg" | "min" | "max" | "count" | "first" | "last" | "median") => f,
                other => return Err(format!("{what}: unknown function {other}")),
            };
            let index: Vec<String> = strings(c, "index").iter().map(|i| need(input, i, what)).collect::<Result<_, _>>()?;
            let group = if index.is_empty() { String::new() } else { format!(" GROUP BY {}", index.join(", ")) };
            single(format!("SELECT * FROM (PIVOT {} ON {column} USING {f}({value}){group})", input.relation))
        }
        "transform.unpivot" => {
            let input = one("in")?;
            let cols = strings(c, "columns");
            if cols.is_empty() {
                return Err(format!("{what}: pick the columns to unpivot"));
            }
            let types: Vec<&str> = cols
                .iter()
                .map(|n| input.columns.iter().find(|c| &c.name == n).map(|c| c.ty.as_str()).ok_or_else(|| format!("{what}: no column {n} in its input")))
                .collect::<Result<_, _>>()?;
            let same = types.windows(2).all(|w| w[0] == w[1]);
            let source = if same {
                input.relation.clone()
            } else {
                let casts: Vec<String> = cols.iter().map(|n| format!("CAST({0} AS VARCHAR) AS {0}", ident(n))).collect();
                format!("(SELECT * REPLACE ({}) FROM {})", casts.join(", "), input.relation)
            };
            let name_as = if s(c, "nameAs").is_empty() { "name" } else { s(c, "nameAs") };
            let value_as = if s(c, "valueAs").is_empty() { "value" } else { s(c, "valueAs") };
            let on: Vec<String> = cols.iter().map(|n| ident(n)).collect();
            single(format!(
                "SELECT * FROM (UNPIVOT {source} ON {} INTO NAME {} VALUE {})",
                on.join(", "),
                ident(name_as),
                ident(value_as)
            ))
        }
        "transform.window" => {
            let input = one("in")?;
            let window = over(input, c, what)?;
            let mut items = Vec::new();
            for f in list(c, "functions") {
                let column = s(f, "column");
                let col = || need(input, column, what);
                let size = f["size"].as_u64().or_else(|| f["size"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                let rows_upto = "ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW";
                let expr = match s(f, "fn") {
                    "row_number" => format!("row_number() OVER ({window})"),
                    "rank" => format!("rank() OVER ({window})"),
                    "dense_rank" => format!("dense_rank() OVER ({window})"),
                    "percent_rank" => format!("percent_rank() OVER ({window})"),
                    "lag" => format!("lag({}, {}) OVER ({window})", col()?, size.max(1)),
                    "lead" => format!("lead({}, {}) OVER ({window})", col()?, size.max(1)),
                    "running_sum" => format!("sum({}) OVER ({window} {rows_upto})", col()?),
                    "running_avg" => format!("avg({}) OVER ({window} {rows_upto})", col()?),
                    "moving_avg" => {
                        let n = size.max(2) - 1;
                        format!("avg({}) OVER ({window} ROWS BETWEEN {n} PRECEDING AND CURRENT ROW)", col()?)
                    }
                    other => return Err(format!("{what}: unknown function {other}")),
                };
                let name = if s(f, "as").is_empty() { format!("{}_{}", s(f, "fn"), column).trim_end_matches('_').to_string() } else { s(f, "as").to_string() };
                items.push(format!("{expr} AS {}", ident(&name)));
            }
            if items.is_empty() {
                return Err(format!("{what}: add a function"));
            }
            single(format!("SELECT *, {} FROM {}", items.join(", "), input.relation))
        }
        "transform.fill" => {
            let input = one("in")?;
            let order = order_by(input, &list(c, "orderBy"), what)?;
            let order = if order.is_empty() { String::new() } else { format!("ORDER BY {order} ") };
            let mut replace = Vec::new();
            for col in list(c, "columns") {
                let name = s(col, "name");
                let q = need(input, name, what)?;
                let expr = match s(col, "strategy") {
                    "" | "value" => format!("coalesce({q}, {})", value_literal(&col["value"])),
                    "zero" => format!("coalesce({q}, 0)"),
                    "mean" => format!("coalesce({q}, avg({q}) OVER ())"),
                    "previous" => format!("coalesce({q}, last_value({q} IGNORE NULLS) OVER ({order}ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW))"),
                    "next" => format!("coalesce({q}, first_value({q} IGNORE NULLS) OVER ({order}ROWS BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING))"),
                    other => return Err(format!("{what}: unknown strategy {other}")),
                };
                replace.push(format!("{expr} AS {q}"));
            }
            if replace.is_empty() {
                return Err(format!("{what}: pick a column"));
            }
            single(format!("SELECT * REPLACE ({}) FROM {}", replace.join(", "), input.relation))
        }
        "transform.split_column" => {
            let input = one("in")?;
            let q = need(input, s(c, "column"), what)?;
            let delim = c["delimiter"].as_str().filter(|d| !d.is_empty()).unwrap_or(",");
            let into = strings(c, "into");
            if into.is_empty() {
                return Err(format!("{what}: name the new columns"));
            }
            let parts: Vec<String> = into
                .iter()
                .enumerate()
                .map(|(i, n)| format!("trim(string_split(CAST({q} AS VARCHAR), {})[{}]) AS {}", literal(delim), i + 1, ident(n)))
                .collect();
            let star = if c["keep"].as_bool().unwrap_or(false) { "*".to_string() } else { format!("* EXCLUDE ({q})") };
            single(format!("SELECT {star}, {} FROM {}", parts.join(", "), input.relation))
        }
        "transform.flatten" => {
            let input = one("in")?;
            let name = s(c, "column");
            let col = input.columns.iter().find(|c| c.name == name).ok_or_else(|| format!("{what}: no column {name} in its input"))?;
            let q = ident(name);
            let ty = col.ty.to_uppercase();
            let expr = if ty.ends_with("[]") || ty.starts_with("STRUCT") || ty.starts_with("MAP") {
                format!("unnest({q}, recursive := true)")
            } else {
                // JSON or text holding JSON: a list of values, or one object
                format!("unnest(CASE WHEN json_type(CAST({q} AS JSON)) = 'ARRAY' THEN CAST({q} AS JSON[]) ELSE [CAST({q} AS JSON)] END) AS {q}")
            };
            single(format!("SELECT * EXCLUDE ({q}), {expr} FROM {}", input.relation))
        }
        "transform.limit" => {
            let input = one("in")?;
            let pct = c["samplePercent"].as_f64().unwrap_or(0.0);
            let rows = c["rows"].as_u64().unwrap_or(0);
            let mut sql = format!("SELECT * FROM {}", input.relation);
            if pct > 0.0 {
                if pct > 100.0 {
                    return Err(format!("{what}: a sample is at most 100%"));
                }
                sql.push_str(&format!(" USING SAMPLE {pct} PERCENT (bernoulli)"));
            }
            if rows > 0 {
                sql.push_str(&format!(" LIMIT {rows}"));
            }
            if pct <= 0.0 && rows == 0 {
                return Err(format!("{what}: set rows or a sample percent"));
            }
            single(sql)
        }
        "transform.quality" => {
            let input = one("in")?;
            let mut named = Vec::new();
            for r in list(c, "rules") {
                let column = s(r, "column");
                let q = need(input, column, what)?;
                let check = s(r, "check");
                let ok = match check {
                    "not_null" => format!("{q} IS NOT NULL"),
                    "unique" => format!("count(*) OVER (PARTITION BY {q}) = 1"),
                    "range" => {
                        let mut parts = Vec::new();
                        if !r["min"].is_null() && r["min"] != "" {
                            parts.push(format!("{q} >= {}", value_literal(&r["min"])));
                        }
                        if !r["max"].is_null() && r["max"] != "" {
                            parts.push(format!("{q} <= {}", value_literal(&r["max"])));
                        }
                        if parts.is_empty() {
                            return Err(format!("{what}: give a minimum or a maximum for {column}"));
                        }
                        parts.join(" AND ")
                    }
                    "regex" => format!("regexp_full_match(CAST({q} AS VARCHAR), {})", literal(s(r, "pattern"))),
                    "in_set" => {
                        let items: Vec<String> = values_of(&r["values"]).iter().map(value_literal).collect();
                        if items.is_empty() {
                            return Err(format!("{what}: list the allowed values of {column}"));
                        }
                        format!("{q} IN ({})", items.join(", "))
                    }
                    other => return Err(format!("{what}: unknown check {other}")),
                };
                named.push((format!("{column} {check}"), format!("coalesce({ok}, FALSE)")));
            }
            if named.is_empty() {
                return Err(format!("{what}: add a rule"));
            }
            // the rules over the rows, once (window rules need the whole input)
            let flags: Vec<String> = named.iter().enumerate().map(|(i, (_, ok))| format!("{ok} AS \"__q{i}\"")).collect();
            let checked = format!("(SELECT *, {} FROM {})", flags.join(", "), input.relation);
            let all_ok: Vec<String> = (0..named.len()).map(|i| format!("\"__q{i}\"")).collect();
            let excluded: Vec<String> = (0..named.len()).map(|i| format!("\"__q{i}\"")).collect();
            let exclude = format!("EXCLUDE ({})", excluded.join(", "));
            match s(c, "action") {
                "drop" => single(format!("SELECT * {exclude} FROM {checked} WHERE {}", all_ok.join(" AND "))),
                "flag" => {
                    let labels: Vec<String> = named
                        .iter()
                        .enumerate()
                        .map(|(i, (label, _))| format!("CASE WHEN NOT \"__q{i}\" THEN {} END", literal(label)))
                        .collect();
                    single(format!(
                        "SELECT * {exclude}, list_filter([{}], x -> x IS NOT NULL) AS \"_quality_errors\" FROM {checked}",
                        labels.join(", ")
                    ))
                }
                _ => Ok(Compiled {
                    outputs: vec![("out".into(), format!("SELECT * FROM {}", input.relation))],
                    checks: named
                        .iter()
                        .enumerate()
                        .map(|(i, (label, _))| Check {
                            count_sql: format!("SELECT count(*) FROM {checked} WHERE NOT \"__q{i}\""),
                            message: format!("{what}: rows break the rule {label}"),
                        })
                        .collect(),
                }),
            }
        }
        "transform.sql" => {
            let sql = checked_select(s(c, "sql"))?;
            let mut ctes = Vec::new();
            for (port, items) in inputs {
                if let Some(i) = items.first() {
                    let name = if port == "in" { "input" } else { port.as_str() };
                    ctes.push(format!("{name} AS (SELECT * FROM {})", i.relation));
                }
            }
            single(format!("WITH {} SELECT * FROM ({sql})", ctes.join(", ")))
        }
        other => Err(format!("{other} is not a transformation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(kind: &str, config: Value) -> Node {
        Node { id: "n".into(), kind: kind.into(), name: String::new(), position: Default::default(), config, parent: None }
    }

    fn input(relation: &str, cols: &[(&str, &str)]) -> Input {
        Input { relation: relation.into(), columns: cols.iter().map(|(n, t)| Col::new(n, t)).collect() }
    }

    fn one(i: Input) -> BTreeMap<String, Vec<Input>> {
        BTreeMap::from([("in".to_string(), vec![i])])
    }

    fn orders() -> Input {
        input("n_src", &[("id", "BIGINT"), ("region", "VARCHAR"), ("amount", "DOUBLE"), ("at", "TIMESTAMP")])
    }

    fn sql(kind: &str, config: Value) -> String {
        compile(&node(kind, config), &one(orders())).unwrap().outputs[0].1.clone()
    }

    #[test]
    fn filter_rules_quote_values_and_columns() {
        assert_eq!(
            sql("transform.filter", json!({ "rules": [
                { "column": "region", "op": "in", "value": "Sul, Norte" },
                { "column": "amount", "op": ">", "value": 10 }
            ]})),
            "SELECT * FROM n_src WHERE (\"region\" IN ('Sul', 'Norte') AND \"amount\" > 10)"
        );
        let err = compile(&node("transform.filter", json!({ "rules": [{ "column": "nope", "op": "=", "value": 1 }] })), &one(orders())).unwrap_err();
        assert_eq!(err, "Filter: no column nope in its input");
    }

    #[test]
    fn aggregate_groups_and_buckets_time() {
        assert_eq!(
            sql("transform.aggregate", json!({ "groupBy": ["region"], "measures": [
                { "column": "amount", "fn": "sum", "as": "total" },
                { "fn": "count" },
                { "column": "amount", "fn": "percentile", "param": 90 }
            ]})),
            "SELECT \"region\", sum(\"amount\") AS \"total\", count(*) AS \"count\", quantile_cont(\"amount\", 0.9) AS \"percentile_amount\" FROM n_src GROUP BY \"region\""
        );
        let bucketed = sql("transform.aggregate", json!({ "timeBucket": { "column": "at", "interval": "15 minutes" }, "measures": [{ "column": "amount", "fn": "avg" }] }));
        assert!(bucketed.starts_with("SELECT time_bucket(INTERVAL '15 minute', CAST(\"at\" AS TIMESTAMP)) AS \"window_start\""), "{bucketed}");
        assert!(bucketed.ends_with("GROUP BY 1, 2 ORDER BY 1"), "{bucketed}");
    }

    #[test]
    fn derive_replaces_existing_columns_and_adds_new_ones() {
        assert_eq!(
            sql("transform.derive", json!({ "columns": [
                { "name": "amount", "expression": "amount * 2" },
                { "name": "big", "expression": "amount > 100" }
            ]})),
            "SELECT * REPLACE ((amount * 2) AS \"amount\"), (amount > 100) AS \"big\" FROM n_src"
        );
    }

    #[test]
    fn convert_casts_with_try_by_default() {
        assert_eq!(
            sql("transform.convert", json!({ "columns": [
                { "name": "id", "type": "string" },
                { "name": "region", "type": "date", "format": "%d/%m/%Y" }
            ]})),
            "SELECT * REPLACE (TRY_CAST(\"id\" AS VARCHAR) AS \"id\", CAST(try_strptime(CAST(\"region\" AS VARCHAR), '%d/%m/%Y') AS DATE) AS \"region\") FROM n_src"
        );
        assert!(duck_type("decimal(10,2)").is_ok());
        assert!(duck_type("decimal(2,10)").is_err());
    }

    #[test]
    fn join_keeps_one_key_and_renames_clashes() {
        let mut inputs = BTreeMap::new();
        inputs.insert("left".to_string(), vec![input("n_a", &[("id", "BIGINT"), ("name", "VARCHAR")])]);
        inputs.insert("right".to_string(), vec![input("n_b", &[("id", "BIGINT"), ("name", "VARCHAR"), ("city", "VARCHAR")])]);
        let out = compile(&node("transform.join", json!({ "kind": "left", "on": [{ "left": "id", "right": "id" }] })), &inputs).unwrap();
        assert_eq!(
            out.outputs[0].1,
            "SELECT l.\"id\", l.\"name\", r.\"name\" AS \"right_name\", r.\"city\" FROM n_a AS l LEFT JOIN n_b AS r ON l.\"id\" = r.\"id\""
        );
    }

    #[test]
    fn split_sends_each_row_to_its_first_branch() {
        let out = compile(
            &node("transform.split", json!({ "branches": [
                { "name": "big", "condition": "amount > 100" },
                { "name": "mid", "condition": "amount > 10" }
            ]})),
            &one(orders()),
        )
        .unwrap();
        let ports: Vec<&str> = out.outputs.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(ports, ["big", "mid", "default"]);
        assert_eq!(out.outputs[1].1, "SELECT * FROM n_src WHERE coalesce((amount > 10), FALSE) AND NOT (coalesce((amount > 100), FALSE))");
    }

    #[test]
    fn quality_fail_makes_checks_and_flag_lists_the_broken_rules() {
        let fail = compile(&node("transform.quality", json!({ "rules": [{ "column": "id", "check": "unique" }] })), &one(orders())).unwrap();
        assert_eq!(fail.checks.len(), 1);
        assert!(fail.checks[0].count_sql.contains("count(*) OVER (PARTITION BY \"id\") = 1"));
        let flag = sql("transform.quality", json!({ "action": "flag", "rules": [{ "column": "amount", "check": "range", "min": 0 }] }));
        assert!(flag.contains("list_filter([CASE WHEN NOT \"__q0\" THEN 'amount range' END]"), "{flag}");
    }

    #[test]
    fn sql_component_reads_its_input_and_refuses_other_statements() {
        assert_eq!(sql("transform.sql", json!({ "sql": "SELECT region FROM input;" })), "WITH input AS (SELECT * FROM n_src) SELECT * FROM (SELECT region FROM input)");
        assert!(compile(&node("transform.sql", json!({ "sql": "COPY input TO 'x'" })), &one(orders())).is_err());
        assert!(compile(&node("transform.sql", json!({ "sql": "SELECT 1; DROP TABLE x" })), &one(orders())).is_err());
    }

    #[test]
    fn unpivot_casts_mixed_types_to_text() {
        let out = sql("transform.unpivot", json!({ "columns": ["region", "amount"] }));
        assert!(out.contains("CAST(\"region\" AS VARCHAR) AS \"region\""), "{out}");
        assert!(out.ends_with("INTO NAME \"name\" VALUE \"value\")"), "{out}");
    }

    #[test]
    fn intervals_are_checked() {
        assert_eq!(interval("1 hour").unwrap(), "INTERVAL '1 hour'");
        assert!(interval("soon").is_err());
        assert!(interval("0 days").is_err());
    }
}
