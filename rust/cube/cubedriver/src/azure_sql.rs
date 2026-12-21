//! The statements an Azure Storage connection runs on its query connection
//! (a ClickHouse one, such as SofiaDB), rewritten before they go:
//!
//! * `azureBlobStorage('<container>', '<path>', …)` gets the account's
//!   credential as its first argument (a connection string with a short-lived
//!   SAS, or the access key): the statement never carries it;
//! * `h5_ls('<container>', '<path.h5>')` becomes the rows of what the HDF5 file
//!   holds, read here from its header, inlined with `values(…)`;
//! * `h5_sample(…)` and `h5_slice(…)` become the values read of a dataset
//!   (every n-th one, or a slice as it is), a row each;
//! * `blob_ls('<container>', '<prefix>')` becomes the files whose path starts
//!   with the prefix, every level below it, listed here through the Blob API
//!   (a flat listing, quick on any tree), inlined the same way.
//!
//! Calls are found outside string literals, quoted identifiers and comments;
//! their arguments must be string literals.

use crate::error::{DriverError, Result};

/// The function that reads files of the account (ClickHouse's).
pub const BLOB_FUNCTION: &str = "azureBlobStorage";
/// The function that lists what an HDF5 file holds.
pub const H5_FUNCTION: &str = "h5_ls";
/// `h5_ls` calls in one statement at most.
pub const MAX_H5_CALLS: usize = 20;

/// The function that reads every n-th value of a dataset of an HDF5 file.
pub const SAMPLE_FUNCTION: &str = "h5_sample";
/// `h5_sample` calls in one statement at most.
pub const MAX_SAMPLE_CALLS: usize = 4;
/// Values one `h5_sample` call returns when the call names no number.
pub const DEFAULT_SAMPLE_POINTS: usize = 5000;
/// Values all `h5_sample` calls of a statement return at most (the query
/// connection refuses a statement over 256 KiB).
pub const MAX_SAMPLE_POINTS: usize = 15000;

/// The function that reads a slice of a dataset, as it is.
pub const SLICE_FUNCTION: &str = "h5_slice";

/// The function that lists the files under a prefix.
pub const LS_FUNCTION: &str = "blob_ls";
/// `blob_ls` calls in one statement at most.
pub const MAX_LS_CALLS: usize = 5;
/// Files one `blob_ls` call lists at most, sent beside the statement as a
/// table (external data) on a ClickHouse query connection.
pub const MAX_LS_ROWS: usize = 1_000_000;
/// Files one `blob_ls` call lists at most when its rows must be written in
/// the statement (a query connection that takes no tables beside it).
pub const MAX_INLINE_LS_ROWS: usize = 1000;
/// Bytes of listed rows a statement carries at most, all `blob_ls` calls
/// together, when written in it: the query connection refuses a statement
/// over 256 KiB.
pub const MAX_LS_BYTES: usize = 200_000;
/// The columns of `blob_ls`.
pub const LS_STRUCTURE: &str =
    "container String, path String, name String, size UInt64, last_modified DateTime('UTC')";

/// The columns of `h5_ls`, in ClickHouse's `values` structure.
pub const H5_STRUCTURE: &str =
    "h5_container String, h5_path String, path String, kind String, shape String, dtype String, attributes String";

fn bad(message: impl Into<String>) -> DriverError {
    DriverError::Query(message.into())
}

/// A call of a function by name, found in a statement.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// Where the name starts.
    pub start: usize,
    /// Just after `(`.
    pub open: usize,
    /// Just after `)`, when every argument is a string literal.
    pub end: Option<usize>,
    /// The string-literal arguments from the first, as far as they go, with
    /// the end of each.
    pub args: Vec<(String, usize)>,
}

/// A string literal at `at` (`'…'`, `''` and `\` escapes): its value and end.
fn literal(sql: &str, at: usize) -> Option<(String, usize)> {
    let bytes = sql.as_bytes();
    if bytes.get(at) != Some(&b'\'') {
        return None;
    }
    let mut out = String::new();
    let mut i = at + 1;
    let mut chars = sql[i..].char_indices().peekable();
    while let Some((offset, c)) = chars.next() {
        match c {
            '\'' => {
                if let Some((_, '\'')) = chars.peek() {
                    chars.next();
                    out.push('\'');
                } else {
                    i += offset + 1;
                    return Some((out, i));
                }
            }
            '\\' => {
                let (_, next) = chars.next()?;
                out.push(match next {
                    'n' => '\n',
                    't' => '\t',
                    '0' => '\0',
                    other => other,
                });
            }
            other => out.push(other),
        }
    }
    None
}

/// An unsigned integer literal at `at`: its digits and end.
fn number(sql: &str, at: usize) -> Option<(String, usize)> {
    let bytes = sql.as_bytes();
    let end = at + bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    let next = bytes.get(end);
    (end > at && !matches!(next, Some(b) if b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.'))
        .then(|| (sql[at..end].to_string(), end))
}

fn skip_space(sql: &str, mut at: usize) -> usize {
    let bytes = sql.as_bytes();
    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
        at += 1;
    }
    at
}

/// Every call of `name` (any case) in `sql`, outside literals, quoted
/// identifiers and comments.
pub fn calls(sql: &str, name: &str) -> Vec<Call> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' => {
                i = literal(sql, i).map(|(_, end)| end).unwrap_or(bytes.len());
            }
            b'"' | b'`' => {
                i = sql[i + 1..].find(b as char).map(|p| i + 1 + p + 1).unwrap_or(bytes.len());
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = sql[i..].find('\n').map(|p| i + p + 1).unwrap_or(bytes.len());
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..].find("*/").map(|p| i + 2 + p + 2).unwrap_or(bytes.len());
            }
            _ if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let qualified = start > 0 && bytes[start - 1] == b'.';
                if qualified || !sql[start..i].eq_ignore_ascii_case(name) {
                    continue;
                }
                let paren = skip_space(sql, i);
                if bytes.get(paren) != Some(&b'(') {
                    continue;
                }
                let open = paren + 1;
                let mut args = Vec::new();
                let mut at = skip_space(sql, open);
                let mut end = None;
                if bytes.get(at) == Some(&b')') {
                    end = Some(at + 1);
                } else {
                    while let Some((value, after)) = literal(sql, at).or_else(|| number(sql, at)) {
                        args.push((value, after));
                        at = skip_space(sql, after);
                        match bytes.get(at) {
                            Some(b',') => at = skip_space(sql, at + 1),
                            Some(b')') => {
                                end = Some(at + 1);
                                break;
                            }
                            _ => break,
                        }
                    }
                }
                out.push(Call { start, open, end, args });
                i = open;
            }
            _ => i += 1,
        }
    }
    out
}

/// A ClickHouse string literal.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// The containers the `azureBlobStorage` calls of `sql` read; an error when
/// one does not name its container with a literal, or names a URL or a
/// connection string (the credential is the connection's, never the
/// statement's).
pub fn blob_containers(sql: &str) -> Result<Vec<String>> {
    let mut containers = Vec::new();
    for call in calls(sql, BLOB_FUNCTION) {
        let Some((container, _)) = call.args.first() else {
            return Err(bad(format!(
                "write {BLOB_FUNCTION}('<container>', '<path>', '<format>'): the connection adds the account and its credential"
            )));
        };
        if container.contains("://") || container.contains('=') || container.contains(';') {
            return Err(bad(format!(
                "{BLOB_FUNCTION} takes the container first, not a URL or a connection string: the connection adds the account and its credential"
            )));
        }
        if container.is_empty() || container.contains('/') {
            return Err(bad(format!("{container:?} is not a container name")));
        }
        if !containers.contains(container) {
            containers.push(container.clone());
        }
    }
    Ok(containers)
}

/// `sql` with `credential(container)` as the first argument of every
/// `azureBlobStorage` call (checked by [`blob_containers`] first).
pub fn with_credentials(sql: &str, credential: &dyn Fn(&str) -> String) -> Result<String> {
    blob_containers(sql)?;
    let mut out = String::with_capacity(sql.len() + 256);
    let mut last = 0;
    for call in calls(sql, BLOB_FUNCTION) {
        let (container, _) = &call.args[0];
        out.push_str(&sql[last..call.open]);
        out.push_str(&quote(&credential(container)));
        out.push_str(", ");
        last = skip_space(sql, call.open);
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// The `(container, prefix)` of every `blob_ls` call of `sql` (an empty
/// prefix lists the whole container).
pub fn ls_prefixes(sql: &str) -> Result<Vec<(String, String)>> {
    let found = calls(sql, LS_FUNCTION);
    if found.len() > MAX_LS_CALLS {
        return Err(bad(format!("at most {MAX_LS_CALLS} {LS_FUNCTION} calls in a statement")));
    }
    let mut out = Vec::new();
    for call in found {
        match (call.end, call.args.as_slice()) {
            (Some(_), [(container, _), (prefix, _)]) if !container.is_empty() => {
                let item = (container.clone(), prefix.trim_start_matches('/').to_string());
                if !out.contains(&item) {
                    out.push(item);
                }
            }
            _ => {
                return Err(bad(format!(
                    "write {LS_FUNCTION}('<container>', '<folder/ or prefix>'), both as string literals"
                )))
            }
        }
    }
    Ok(out)
}

/// One file `blob_ls` lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Blob {
    /// Its path in the container.
    pub path: String,
    pub size: u64,
    /// `YYYY-MM-DD hh:mm:ss`, UTC; empty when unknown.
    pub last_modified: String,
}

/// The subquery `blob_ls(container, prefix)` becomes, with the rows that fit
/// in `budget` bytes.
pub fn ls_subquery(container: &str, blobs: &[Blob], budget: usize) -> String {
    let mut rows = Vec::new();
    let mut used = 0;
    for b in blobs {
        let name = b.path.rsplit('/').next().unwrap_or(&b.path);
        let when = if b.last_modified.is_empty() { "1970-01-01 00:00:00" } else { &b.last_modified };
        let row = format!("({}, {}, {}, {}, {})", quote(container), quote(&b.path), quote(name), b.size, quote(when));
        used += row.len() + 2;
        if used > budget {
            break;
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return format!(
            "(SELECT {} AS container, '' AS path, '' AS name, toUInt64(0) AS size, toDateTime(0, 'UTC') AS last_modified WHERE 0)",
            quote(container)
        );
    }
    format!("(SELECT * FROM values({}, {}))", quote(LS_STRUCTURE), rows.join(", "))
}

/// The name the table of the `index`-th listed prefix is sent by.
pub fn ls_table_name(index: usize) -> String {
    format!("_blob_ls_{index}")
}

/// The subquery `blob_ls` becomes when its rows are sent beside the
/// statement as the table `name`.
pub fn ls_table_subquery(name: &str) -> String {
    format!("(SELECT * FROM {name})")
}

/// The rows of `blob_ls` as TabSeparated, in [`LS_STRUCTURE`]'s order.
pub fn ls_tsv(container: &str, blobs: &[Blob]) -> Vec<u8> {
    use crate::driver::tsv_field;
    let mut out = Vec::with_capacity(blobs.len() * 160);
    for b in blobs {
        let name = b.path.rsplit('/').next().unwrap_or(&b.path);
        let when = if b.last_modified.is_empty() { "1970-01-01 00:00:00" } else { &b.last_modified };
        out.extend_from_slice(
            format!("{}\t{}\t{}\t{}\t{}\n", tsv_field(container), tsv_field(&b.path), tsv_field(name), b.size, tsv_field(when))
                .as_bytes(),
        );
    }
    out
}

/// `sql` with every `blob_ls` call replaced by `subquery(container, prefix)`.
pub fn with_ls(sql: &str, subquery: &dyn Fn(&str, &str) -> String) -> Result<String> {
    ls_prefixes(sql)?;
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for call in calls(sql, LS_FUNCTION) {
        let (container, prefix) = (&call.args[0].0, call.args[1].0.trim_start_matches('/'));
        out.push_str(&sql[last..call.start]);
        out.push_str(&subquery(container, prefix));
        last = call.end.expect("checked by ls_prefixes");
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// What one `h5_sample` call reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SampleCall {
    pub container: String,
    pub path: String,
    /// Empty: the largest numeric dataset.
    pub dataset: String,
    pub points: usize,
    /// The time window, as written (empty: open).
    pub from: String,
    pub to: String,
}

impl SampleCall {
    /// The window's ends, parsed.
    pub fn window(&self) -> (Option<chrono::DateTime<chrono::Utc>>, Option<chrono::DateTime<chrono::Utc>>) {
        let parse = |t: &str| crate::minio::catalog::hdf5::parse_time(&serde_json::Value::String(t.to_string()));
        (parse(&self.from), parse(&self.to))
    }
}

/// The `h5_sample('<container>', '<path.h5>'[, '<dataset>'[, points[, '<from>'[, '<to>']]]])`
/// calls of `sql`, their points shared within [`MAX_SAMPLE_POINTS`].
pub fn sample_calls(sql: &str) -> Result<Vec<(Call, SampleCall)>> {
    sample_calls_in(sql, readers(sql))
}

/// The `h5_sample` and `h5_slice` calls of `sql`: they share the values a
/// statement may carry. Counted on the statement as written, before either
/// is replaced.
pub fn readers(sql: &str) -> usize {
    calls(sql, SAMPLE_FUNCTION).len() + calls(sql, SLICE_FUNCTION).len()
}

/// [`sample_calls`], `readers` sharing the values.
pub fn sample_calls_in(sql: &str, readers: usize) -> Result<Vec<(Call, SampleCall)>> {
    let found = calls(sql, SAMPLE_FUNCTION);
    if readers > MAX_SAMPLE_CALLS {
        return Err(bad(format!("at most {MAX_SAMPLE_CALLS} {SAMPLE_FUNCTION} and {SLICE_FUNCTION} calls in a statement")));
    }
    let share = MAX_SAMPLE_POINTS / readers.max(1);
    let usage = || {
        bad(format!(
            "write {SAMPLE_FUNCTION}('<container>', '<path of the .h5 file>', '<dataset, empty for the largest>', <points>, \
             '<from, UTC>', '<to, UTC>'), all but the first two optional"
        ))
    };
    let mut out = Vec::new();
    for call in found {
        let args: Vec<&str> = call.args.iter().map(|(a, _)| a.as_str()).collect();
        let (container, path, dataset, points, from, to) = match (call.end, args.as_slice()) {
            (Some(_), [c, p]) => (*c, *p, "", "", "", ""),
            (Some(_), [c, p, d]) => (*c, *p, *d, "", "", ""),
            (Some(_), [c, p, d, n]) => (*c, *p, *d, *n, "", ""),
            (Some(_), [c, p, d, n, f]) => (*c, *p, *d, *n, *f, ""),
            (Some(_), [c, p, d, n, f, t]) => (*c, *p, *d, *n, *f, *t),
            _ => return Err(usage()),
        };
        let points = (!points.is_empty()).then_some(points);
        for t in [from, to].into_iter().filter(|t| !t.is_empty()) {
            if crate::minio::catalog::hdf5::parse_time(&serde_json::Value::String(t.to_string())).is_none() {
                return Err(bad(format!(
                    "{SAMPLE_FUNCTION}: '{t}' is not a time: write 'YYYY-MM-DD hh:mm:ss[.ffffff]' (UTC)"
                )));
            }
        }
        if container.is_empty() || path.is_empty() {
            return Err(usage());
        }
        let points = match points {
            None => DEFAULT_SAMPLE_POINTS,
            Some(n) => n.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(usage)?,
        };
        let item = SampleCall {
            container: container.to_string(),
            path: path.trim_start_matches('/').to_string(),
            dataset: dataset.to_string(),
            points: points.min(share).max(1),
            from: from.to_string(),
            to: to.to_string(),
        };
        out.push((call, item));
    }
    Ok(out)
}

/// What one `h5_slice` call reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SliceCall {
    pub container: String,
    pub path: String,
    /// Empty: the largest numeric dataset.
    pub dataset: String,
    pub axis0: crate::minio::catalog::hdf5::AxisSpec,
    pub axis1: crate::minio::catalog::hdf5::AxisSpec,
    /// Values it may return.
    pub limit: usize,
}

/// The `h5_slice('<container>', '<path.h5>', '<dataset>', '<axis 0>'[, '<axis 1>'])`
/// calls of `sql`, their values shared within [`MAX_SAMPLE_POINTS`].
pub fn slice_calls(sql: &str) -> Result<Vec<(Call, SliceCall)>> {
    slice_calls_in(sql, readers(sql))
}

/// [`slice_calls`], `readers` sharing the values.
pub fn slice_calls_in(sql: &str, readers: usize) -> Result<Vec<(Call, SliceCall)>> {
    use crate::minio::catalog::hdf5::{parse_axis, AxisSpec};
    let found = calls(sql, SLICE_FUNCTION);
    if readers > MAX_SAMPLE_CALLS {
        return Err(bad(format!("at most {MAX_SAMPLE_CALLS} {SAMPLE_FUNCTION} and {SLICE_FUNCTION} calls in a statement")));
    }
    let limit = MAX_SAMPLE_POINTS / readers.max(1);
    let usage = || {
        bad(format!(
            "write {SLICE_FUNCTION}('<container>', '<path of the .h5 file>', '<dataset, empty for the largest>', \
             '<samples: start:end[:step], or from : to[ : step] in UTC>'[, '<channels: start:end[:step]>'])"
        ))
    };
    let mut out = Vec::new();
    for call in found {
        let args: Vec<&str> = call.args.iter().map(|(a, _)| a.as_str()).collect();
        let (container, path, dataset, a0, a1) = match (call.end, args.as_slice()) {
            (Some(_), [c, p, d, a]) => (*c, *p, *d, *a, ""),
            (Some(_), [c, p, d, a, b]) => (*c, *p, *d, *a, *b),
            _ => return Err(usage()),
        };
        if container.is_empty() || path.is_empty() {
            return Err(usage());
        }
        let axis = |text: &str| parse_axis(text).map_err(|e| bad(format!("{SLICE_FUNCTION}: {e}")));
        let axis1 = axis(a1)?;
        if matches!(axis1, AxisSpec::Time { .. }) {
            return Err(bad(format!("{SLICE_FUNCTION}: the channels have no time; give them as start:end[:step]")));
        }
        out.push((
            call.clone(),
            SliceCall {
                container: container.to_string(),
                path: path.trim_start_matches('/').to_string(),
                dataset: dataset.to_string(),
                axis0: axis(a0)?,
                axis1,
                limit,
            },
        ));
    }
    Ok(out)
}

/// `sql` with every `h5_slice` call replaced by `subquery(call)`.
pub fn with_slices(sql: &str, readers: usize, subquery: &dyn Fn(&SliceCall) -> String) -> Result<String> {
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for (call, item) in slice_calls_in(sql, readers)? {
        out.push_str(&sql[last..call.start]);
        out.push_str(&subquery(&item));
        last = call.end.expect("checked by slice_calls");
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// The columns `h5_sample` gives.
pub const SAMPLE_COLUMNS: &str =
    "h5_container, h5_path, dataset, sample, channel, value, time";

/// A value as a ClickHouse number literal.
fn number_literal(v: f64, float32: bool) -> String {
    if v.is_nan() {
        "nan".to_string()
    } else if v.is_infinite() {
        if v > 0.0 { "inf" } else { "-inf" }.to_string()
    } else if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else if float32 {
        format!("{:e}", v as f32)
    } else {
        format!("{v:e}")
    }
}

/// The subquery `h5_sample(…)` becomes: a row for each value read, with
/// its sample and channel index in the dataset and, when the file tells
/// when sample 0 was taken and the rate, its time.
pub fn sample_subquery(call: &SampleCall, sample: &crate::minio::catalog::hdf5::Sample) -> String {
    rows_subquery(&call.container, &call.path, sample)
}

/// The rows of what was read of a dataset (`h5_sample`, `h5_slice`).
pub fn rows_subquery(container: &str, path: &str, sample: &crate::minio::catalog::hdf5::Sample) -> String {
    let channels = sample.counts.get(1).copied().unwrap_or(1).max(1);
    let step0 = sample.steps.first().copied().unwrap_or(1);
    let first = sample.first;
    let first_channel = sample.first_channel;
    let step1 = sample.steps.get(1).copied().unwrap_or(1);
    let values: Vec<String> = sample.values.iter().map(|v| number_literal(*v, sample.float32)).collect();
    let time = match (sample.start_time, sample.rate_hz) {
        (Some(start), Some(rate)) if rate > 0.0 => format!(
            "addMicroseconds(toDateTime64({}, 6, 'UTC'), toInt64(round(sample * {})))",
            quote(&start.format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
            1e6 / rate
        ),
        _ => "CAST(NULL AS Nullable(DateTime64(6, 'UTC')))".to_string(),
    };
    format!(
        "(SELECT {} AS h5_container, {} AS h5_path, {} AS dataset, \
         toUInt64({first} + intDiv(i - 1, {channels}) * {step0}) AS sample, toUInt64({first_channel} + ((i - 1) % {channels}) * {step1}) AS channel, \
         value, {time} AS time \
         FROM (SELECT CAST([{}] AS Array(Float64)) AS vals) ARRAY JOIN vals AS value, arrayEnumerate(vals) AS i)",
        quote(container),
        quote(path),
        quote(&sample.dataset),
        values.join(","),
    )
}

/// `sql` with every `h5_sample` call replaced by `subquery(call)`.
pub fn with_samples(sql: &str, readers: usize, subquery: &dyn Fn(&SampleCall) -> String) -> Result<String> {
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for (call, item) in sample_calls_in(sql, readers)? {
        out.push_str(&sql[last..call.start]);
        out.push_str(&subquery(&item));
        last = call.end.expect("checked by sample_calls");
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// The files the `h5_ls` calls of `sql` read: `(container, path)`.
pub fn h5_files(sql: &str) -> Result<Vec<(String, String)>> {
    let found = calls(sql, H5_FUNCTION);
    if found.len() > MAX_H5_CALLS {
        return Err(bad(format!("at most {MAX_H5_CALLS} {H5_FUNCTION} calls in a statement")));
    }
    let mut files = Vec::new();
    for call in found {
        match (call.end, call.args.as_slice()) {
            (Some(_), [(container, _), (path, _)]) if !container.is_empty() && !path.is_empty() => {
                let file = (container.clone(), path.trim_start_matches('/').to_string());
                if !files.contains(&file) {
                    files.push(file);
                }
            }
            _ => {
                return Err(bad(format!(
                    "write {H5_FUNCTION}('<container>', '<path of the .h5 file>'), both as string literals"
                )))
            }
        }
    }
    Ok(files)
}

/// One row of `h5_ls`: an object of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct H5Object {
    pub path: String,
    /// `group` or `dataset`.
    pub kind: &'static str,
    /// JSON array, empty for a group.
    pub shape: String,
    pub dtype: String,
    /// JSON object of the attributes.
    pub attributes: String,
}

/// The objects a header walk found: every dataset, and every group with
/// attributes (the root included), by path.
pub fn h5_objects(json: &serde_json::Value) -> Vec<H5Object> {
    use std::collections::BTreeMap;
    let empty = serde_json::Map::new();
    let attributes = json.get("attributes").and_then(|v| v.as_object()).unwrap_or(&empty);
    let datasets = json.get("datasets").and_then(|v| v.as_object()).unwrap_or(&empty);
    let mut paths: BTreeMap<&str, ()> = BTreeMap::new();
    for key in attributes.keys().chain(datasets.keys()) {
        paths.insert(key, ());
    }
    paths
        .keys()
        .map(|path| {
            let dataset = datasets.get(*path);
            H5Object {
                path: path.to_string(),
                kind: if dataset.is_some() { "dataset" } else { "group" },
                shape: dataset
                    .and_then(|d| d.get("shape"))
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                dtype: dataset
                    .and_then(|d| d.get("dtype"))
                    .and_then(|t| t.as_str())
                    .unwrap_or_default()
                    .to_string(),
                attributes: attributes
                    .get(*path)
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "{}".to_string()),
            }
        })
        .collect()
}

/// The subquery `h5_ls(container, path)` becomes.
pub fn h5_subquery(container: &str, path: &str, objects: &[H5Object]) -> String {
    if objects.is_empty() {
        return format!(
            "(SELECT {}, {}, '' AS path, '' AS kind, '' AS shape, '' AS dtype, '' AS attributes WHERE 0)",
            format_args!("{} AS h5_container", quote(container)),
            format_args!("{} AS h5_path", quote(path)),
        );
    }
    let rows: Vec<String> = objects
        .iter()
        .map(|o| {
            format!(
                "({}, {}, {}, {}, {}, {}, {})",
                quote(container),
                quote(path),
                quote(&o.path),
                quote(o.kind),
                quote(&o.shape),
                quote(&o.dtype),
                quote(&o.attributes),
            )
        })
        .collect();
    format!("(SELECT * FROM values({}, {}))", quote(H5_STRUCTURE), rows.join(", "))
}

/// `sql` with every `h5_ls` call replaced by `subquery(container, path)`.
pub fn with_h5(sql: &str, subquery: &dyn Fn(&str, &str) -> String) -> Result<String> {
    h5_files(sql)?;
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for call in calls(sql, H5_FUNCTION) {
        let (container, path) = (&call.args[0].0, call.args[1].0.trim_start_matches('/'));
        out.push_str(&sql[last..call.start]);
        out.push_str(&subquery(container, path));
        last = call.end.expect("checked by h5_files");
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

/// `text` with every secret replaced by `***`.
pub fn scrub(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets.iter().filter(|s| s.len() >= 8) {
        out = out.replace(secret.as_str(), "***");
    }
    // A SAS signature, whatever else hides it.
    while let Some(at) = out.find("sig=") {
        let end = out[at..]
            .find(|c: char| c == '&' || c == '\'' || c == ';' || c.is_whitespace())
            .map(|p| at + p)
            .unwrap_or(out.len());
        if &out[at..end] == "sig=***" {
            break;
        }
        out.replace_range(at..end, "sig=***");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_time_comes_from_the_attributes_nearest_the_dataset() {
        use crate::minio::catalog::hdf5::nearest_timing;
        let attrs = json!({
            "/": {"start_time": "2000-01-01T00:00:00Z", "sampling_rate_hz": 1.0},
            "/Acquisition": {"start_time": "2024-07-16T23:16:24Z", "sampling_rate_hz": 2000.0},
        });
        let (start, rate) = nearest_timing(attrs.as_object().unwrap(), "/Acquisition/data");
        assert_eq!(start.unwrap().to_rfc3339(), "2024-07-16T23:16:24+00:00");
        assert_eq!(rate, Some(2000.0));
        let (start, rate) = nearest_timing(attrs.as_object().unwrap(), "/other");
        assert_eq!(start.unwrap().to_rfc3339(), "2000-01-01T00:00:00+00:00");
        assert_eq!(rate, Some(1.0));
    }

    #[test]
    fn a_time_window_becomes_the_samples_inside_it() {
        use crate::minio::catalog::hdf5::window;
        use chrono::TimeZone;
        let t0 = chrono::Utc.with_ymd_and_hms(2024, 7, 16, 23, 16, 24).unwrap();
        let at = |s: i64, ms: i64| t0 + chrono::Duration::seconds(s) + chrono::Duration::milliseconds(ms);
        // 24,000 samples at 2,000 Hz: 12 s
        assert_eq!(window(24000, t0, 2000.0, Some(at(6, 0)), Some(at(7, 500))), (12000, 15001));
        assert_eq!(window(24000, t0, 2000.0, None, Some(at(1, 0))), (0, 2001));
        assert_eq!(window(24000, t0, 2000.0, Some(at(11, 0)), None), (22000, 24000));
        // outside the file: nothing
        assert_eq!(window(24000, t0, 2000.0, Some(at(20, 0)), None), (24000, 24000));
        assert_eq!(window(24000, t0, 2000.0, None, Some(at(-5, 0))), (0, 0));
    }

    #[test]
    fn reads_the_axes_of_a_slice() {
        use crate::minio::catalog::hdf5::{parse_axis, AxisSpec};
        let at = |s: &str| crate::minio::catalog::hdf5::parse_time(&serde_json::Value::String(s.into()));
        assert_eq!(parse_axis("").unwrap(), AxisSpec::ALL);
        assert_eq!(parse_axis(":").unwrap(), AxisSpec::ALL);
        assert_eq!(parse_axis("7").unwrap(), AxisSpec::Index { start: 7, end: Some(8), step: 1 });
        assert_eq!(parse_axis("100:200").unwrap(), AxisSpec::Index { start: 100, end: Some(200), step: 1 });
        assert_eq!(parse_axis(":200:5").unwrap(), AxisSpec::Index { start: 0, end: Some(200), step: 5 });
        assert_eq!(parse_axis("12000:").unwrap(), AxisSpec::Index { start: 12000, end: None, step: 1 });
        assert_eq!(
            parse_axis("2024-04-07 03:00:13 : 2024-04-07 03:00:13.5").unwrap(),
            AxisSpec::Time { from: at("2024-04-07 03:00:13"), to: at("2024-04-07 03:00:13.5"), step: 1 }
        );
        assert_eq!(
            parse_axis("2024-04-07T03:00:13Z/2024-04-07T03:00:14Z/2").unwrap(),
            AxisSpec::Time { from: at("2024-04-07T03:00:13Z"), to: at("2024-04-07T03:00:14Z"), step: 2 }
        );
        assert_eq!(parse_axis(" : 2024-04-07 03:00:14").unwrap(), AxisSpec::Time { from: None, to: at("2024-04-07 03:00:14"), step: 1 });
        assert_eq!(parse_axis("2024-04-07 03:00:13 : ").unwrap(), AxisSpec::Time { from: at("2024-04-07 03:00:13"), to: None, step: 1 });
        assert!(parse_axis("1:2:0").is_err());
        assert!(parse_axis("a:b").is_err());
        assert!(parse_axis("2024-04-07 03:00:13").is_err());
        assert!(parse_axis("2024-13-40 00:00:00 : 2024-04-07 03:00:14").is_err());
    }

    #[test]
    fn h5_slice_becomes_the_rows_of_the_slice() {
        use crate::minio::catalog::hdf5::{AxisSpec, Sample};
        let sql = "SELECT * FROM h5_slice('curated', 'h5/d.h5', '/Acquisition/data', '12000:12002', '100:103') WHERE channel <> 101";
        let found = slice_calls(sql).unwrap();
        assert_eq!(found[0].1.axis0, AxisSpec::Index { start: 12000, end: Some(12002), step: 1 });
        assert_eq!(found[0].1.axis1, AxisSpec::Index { start: 100, end: Some(103), step: 1 });
        assert_eq!(found[0].1.limit, MAX_SAMPLE_POINTS);
        // Every channel when the second axis is left out; the values shared with h5_sample.
        let both = slice_calls("SELECT 1 FROM h5_slice('c', 'a.h5', '', '0:10') UNION ALL SELECT 1 FROM h5_sample('c', 'a.h5')").unwrap();
        assert_eq!(both[0].1.axis1, AxisSpec::ALL);
        assert_eq!(both[0].1.limit, MAX_SAMPLE_POINTS / 2);
        assert!(slice_calls("SELECT * FROM h5_slice('c', 'a.h5', '')").is_err());
        assert!(slice_calls("SELECT * FROM h5_slice('c', 'a.h5', '', '0:10', '2024-04-07 03:00:13 : 2024-04-07 03:00:14')").is_err());

        let sample = Sample {
            dataset: "/Acquisition/data".into(),
            shape: vec![3000, 3520],
            dtype: "f32".into(),
            first: 12000,
            first_channel: 100,
            steps: vec![1, 1],
            counts: vec![2, 3],
            values: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            float32: true,
            start_time: None,
            rate_hz: None,
        };
        let out = with_slices(sql, readers(sql), &|c| rows_subquery(&c.container, &c.path, &sample)).unwrap();
        assert!(out.contains("toUInt64(12000 + intDiv(i - 1, 3) * 1) AS sample"), "{out}");
        assert!(out.contains("toUInt64(100 + ((i - 1) % 3) * 1) AS channel"), "{out}");
        assert!(out.contains("CAST(NULL AS Nullable(DateTime64(6, 'UTC')))"), "{out}");
        assert!(out.ends_with(" WHERE channel <> 101"));
    }

    #[test]
    fn sample_steps_keep_within_the_points() {
        use crate::minio::catalog::hdf5::sample_steps;
        assert_eq!(sample_steps(&[], 10), Vec::<u64>::new());
        assert_eq!(sample_steps(&[100], 1000), vec![1]);
        assert_eq!(sample_steps(&[24000], 5000), vec![5]);
        // few channels: all kept, the samples thinned
        assert_eq!(sample_steps(&[24000, 3], 5000), vec![15, 1]);
        // many channels: both thinned, within the points
        let s = sample_steps(&[3000, 3520], 5000);
        assert!(3000u64.div_ceil(s[0]) * 3520u64.div_ceil(s[1]) <= 5000, "{s:?}");
        assert!(s[1] > 1);
        assert_eq!(sample_steps(&[10, 10], 5000), vec![1, 1]);
    }

    #[test]
    fn h5_sample_becomes_a_row_per_value_with_its_time() {
        use crate::minio::catalog::hdf5::Sample;
        use chrono::TimeZone;
        let sql = "SELECT * FROM h5_sample('curated', 'h5/f.h5', '/Acquisition/data', 2000) WHERE channel = 0";
        let found = sample_calls(sql).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].1,
            SampleCall {
                container: "curated".into(),
                path: "h5/f.h5".into(),
                dataset: "/Acquisition/data".into(),
                points: 2000,
                from: String::new(),
                to: String::new(),
            }
        );
        // defaults, and the points shared within the cap
        let two = sample_calls("SELECT 1 FROM h5_sample('c', 'a.h5') UNION ALL SELECT 1 FROM h5_sample('c', 'b.h5', '', 99999)").unwrap();
        assert_eq!(two[0].1.points, DEFAULT_SAMPLE_POINTS);
        assert_eq!(two[1].1.points, MAX_SAMPLE_POINTS / 2);
        let windowed = sample_calls("SELECT * FROM h5_sample('c', 'a.h5', '', '', '2024-07-16 23:16:30', '2024-07-16T23:16:31.5Z')").unwrap();
        assert_eq!(windowed[0].1.points, DEFAULT_SAMPLE_POINTS);
        let (from, to) = windowed[0].1.window();
        assert_eq!(from.unwrap().to_rfc3339(), "2024-07-16T23:16:30+00:00");
        assert_eq!(to.unwrap().to_rfc3339(), "2024-07-16T23:16:31.500+00:00");
        assert!(sample_calls("SELECT * FROM h5_sample('c', 'a.h5', '', 100, 'ontem')").is_err());
        assert!(sample_calls("SELECT * FROM h5_sample('c')").is_err());
        assert!(sample_calls("SELECT * FROM h5_sample('c', 'a.h5', '', 0)").is_err());
        assert!(sample_calls("SELECT * FROM h5_sample('c', 'a.h5', '', 1.5)").is_err());

        let sample = Sample {
            dataset: "/Acquisition/data".into(),
            shape: vec![24000, 3],
            dtype: "f32".into(),
            first: 40,
            first_channel: 0,
            steps: vec![8, 1],
            counts: vec![2, 3],
            values: vec![0.5, -1.0, 0.1f32 as f64, f64::NAN, 2.0, 3.0],
            float32: true,
            start_time: Some(chrono::Utc.with_ymd_and_hms(2024, 7, 16, 23, 16, 24).unwrap()),
            rate_hz: Some(2000.0),
        };
        let out = with_samples(sql, readers(sql), &|c| sample_subquery(c, &sample)).unwrap();
        assert!(out.contains("CAST([5e-1,-1,1e-1,nan,2,3] AS Array(Float64))"), "{out}");
        assert!(out.contains("toUInt64(40 + intDiv(i - 1, 3) * 8) AS sample"), "{out}");
        assert!(out.contains("toUInt64(0 + ((i - 1) % 3) * 1) AS channel"), "{out}");
        assert!(out.contains("toDateTime64('2024-07-16 23:16:24.000000', 6, 'UTC'), toInt64(round(sample * 500)))"), "{out}");
        assert!(out.ends_with(") WHERE channel = 0"), "{out}");
        assert!(!out.contains("h5_sample("));
    }

    #[test]
    fn blob_ls_rows_go_as_tab_separated_values() {
        let blobs = vec![
            Blob { path: "raw/a\tb.h5".into(), size: 10, last_modified: "2024-08-04 00:00:10".into() },
            Blob { path: "raw/c.h5".into(), size: 0, last_modified: String::new() },
        ];
        assert_eq!(
            String::from_utf8(ls_tsv("data", &blobs)).unwrap(),
            "data\traw/a\\tb.h5\ta\\tb.h5\t10\t2024-08-04 00:00:10\ndata\traw/c.h5\tc.h5\t0\t1970-01-01 00:00:00\n"
        );
        let sql = with_ls("SELECT count() FROM blob_ls('data', 'raw/')", &|_, _| ls_table_subquery(&ls_table_name(0))).unwrap();
        assert_eq!(sql, "SELECT count() FROM (SELECT * FROM _blob_ls_0)");
    }

    #[test]
    fn blob_ls_becomes_the_files_under_the_prefix() {
        let sql = "SELECT name FROM blob_ls('curated', '/h5/') WHERE endsWith(path, '.h5')";
        assert_eq!(ls_prefixes(sql).unwrap(), [("curated".to_string(), "h5/".to_string())]);
        let blobs = vec![
            Blob { path: "h5/a/x.h5".into(), size: 10, last_modified: "2026-12-19 00:32:00".into() },
            Blob { path: "h5/a/it's.h5".into(), size: 2, last_modified: String::new() },
        ];
        let out = with_ls(sql, &|c, p| {
            assert_eq!((c, p), ("curated", "h5/"));
            ls_subquery(c, &blobs, MAX_LS_BYTES)
        })
        .unwrap();
        assert!(out.contains("('curated', 'h5/a/x.h5', 'x.h5', 10, '2026-12-19 00:32:00')"), "{out}");
        assert!(out.contains("'it\\'s.h5', 2, '1970-01-01 00:00:00'"), "{out}");
        assert!(out.ends_with("WHERE endsWith(path, '.h5')"));
        // over the budget, the rows that fit; none, an empty result of the same columns
        assert_eq!(ls_subquery("c", &blobs, 60).matches("('c'").count(), 1);
        assert!(ls_subquery("c", &[], MAX_LS_BYTES).ends_with("WHERE 0)"));
        assert!(ls_prefixes("SELECT * FROM blob_ls('curated')").is_err());
        assert!(ls_prefixes("SELECT * FROM blob_ls('', 'x')").is_err());
    }

    #[test]
    fn finds_calls_outside_literals_and_comments() {
        let sql = "SELECT 'h5_ls(1)' -- h5_ls('a','b')\n FROM H5_LS ('c', 'd/e.h5') /* h5_ls() */ JOIN x.h5_ls('q','r')";
        let found = calls(sql, "h5_ls");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].args.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["c", "d/e.h5"]);
        assert_eq!(&sql[found[0].start..found[0].end.unwrap()], "H5_LS ('c', 'd/e.h5')");
    }

    #[test]
    fn the_credential_goes_first_and_the_statement_never_names_one() {
        let sql = "SELECT count() FROM azureBlobStorage('curated', 'metadata/*.parquet', 'Parquet') WHERE x = 'azureBlobStorage(''no'')'";
        let out = with_credentials(sql, &|c| format!("BlobEndpoint=https://acct.blob.core.windows.net/;SharedAccessSignature=sr=c&sig=S{c}")).unwrap();
        assert_eq!(
            out,
            "SELECT count() FROM azureBlobStorage('BlobEndpoint=https://acct.blob.core.windows.net/;SharedAccessSignature=sr=c&sig=Scurated', 'curated', 'metadata/*.parquet', 'Parquet') WHERE x = 'azureBlobStorage(''no'')'"
        );
        for sql in [
            "SELECT * FROM azureBlobStorage('https://acct.blob.core.windows.net', 'c', 'p')",
            "SELECT * FROM azureBlobStorage('DefaultEndpointsProtocol=https;AccountKey=k', 'c', 'p')",
            "SELECT * FROM azureBlobStorage(concat('c'), 'p')",
            "SELECT * FROM azureBlobStorage('c/d', 'p')",
        ] {
            assert!(with_credentials(sql, &|_| String::new()).is_err(), "{sql}");
        }
    }

    #[test]
    fn h5_ls_becomes_the_rows_of_the_file() {
        let header = json!({
            "attributes": {"/": {"format": "x"}, "/Acquisition": {"rate": 1000}},
            "datasets": {"/Acquisition/data": {"shape": [3000, 3520], "dtype": "f32"}},
        });
        let objects = h5_objects(&header);
        assert_eq!(
            objects.iter().map(|o| (o.path.as_str(), o.kind, o.shape.as_str(), o.dtype.as_str())).collect::<Vec<_>>(),
            [("/", "group", "", ""), ("/Acquisition", "group", "", ""), ("/Acquisition/data", "dataset", "[3000,3520]", "f32")]
        );
        assert_eq!(objects[1].attributes, r#"{"rate":1000}"#);

        let sql = "SELECT path FROM h5_ls('curated', '/a/it''s.h5') WHERE kind = 'dataset'";
        assert_eq!(h5_files(sql).unwrap(), [("curated".to_string(), "a/it's.h5".to_string())]);
        let out = with_h5(sql, &|c, p| h5_subquery(c, p, &objects[2..])).unwrap();
        assert_eq!(
            out,
            "SELECT path FROM (SELECT * FROM values('h5_container String, h5_path String, path String, kind String, shape String, dtype String, attributes String', ('curated', 'a/it\\'s.h5', '/Acquisition/data', 'dataset', '[3000,3520]', 'f32', '{}'))) WHERE kind = 'dataset'"
        );
        assert!(h5_subquery("c", "p", &[]).ends_with("WHERE 0)"));
        assert!(h5_files("SELECT * FROM h5_ls('c')").is_err());
        assert!(h5_files("SELECT * FROM h5_ls('c', concat('p'))").is_err());
    }

    #[test]
    fn secrets_never_reach_a_message() {
        let message = "Code: 36. bad argument in azureBlobStorage('BlobEndpoint=https://a/;SharedAccessSignature=sv=1&sig=AbC%2Bd', 'c')";
        let out = scrub(message, &["sv=1&sig=AbC%2Bd".to_string()]);
        assert!(!out.contains("AbC"), "{out}");
        assert_eq!(scrub("…&sig=xyz123 more", &[]), "…&sig=*** more");
    }

    #[test]
    fn quotes_for_clickhouse() {
        assert_eq!(quote(r"a'b\c"), r"'a\'b\\c'");
    }
}
