//! File formats of the Storage components: how DuckDB reads and writes the
//! ones it knows (CSV, DAT, TSV, Parquet, JSON, NDJSON, XLSX) and the readers
//! and writers of the others (fixed width, H5, XML, JSON at a record path).

use std::collections::BTreeMap;
use std::io::Cursor;

use serde_json::{Map, Value};

use super::compile::{ident, literal};

/// What `source.storage` reads.
pub const INPUTS: &[&str] = &["auto", "csv", "tsv", "dat", "txt", "fixed", "parquet", "json", "ndjson", "xlsx", "h5", "xml"];
/// What `sink.storage` writes.
pub const OUTPUTS: &[&str] = &["parquet", "csv", "tsv", "dat", "fixed", "json", "ndjson", "xlsx", "h5", "xml"];

/// The format of a file by its extension (`auto`).
pub fn by_extension(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let lower = lower.strip_suffix(".gz").unwrap_or(&lower);
    match lower.rsplit('.').next().unwrap_or("") {
        "csv" => "csv",
        "tsv" | "tab" => "tsv",
        "dat" => "dat",
        "txt" | "prn" => "txt",
        "parquet" | "pq" => "parquet",
        "json" => "json",
        "ndjson" | "jsonl" => "ndjson",
        "xlsx" | "xlsm" => "xlsx",
        "h5" | "hdf5" | "hdf" | "nc" => "h5",
        "xml" => "xml",
        _ => "csv",
    }
}

/// The extension a written file gets.
pub fn extension(format: &str) -> &'static str {
    match format {
        "parquet" => "parquet",
        "csv" => "csv",
        "tsv" => "tsv",
        "dat" | "fixed" => "dat",
        "json" => "json",
        "ndjson" => "ndjson",
        "xlsx" => "xlsx",
        "h5" => "h5",
        "xml" => "xml",
        _ => "dat",
    }
}

pub fn content_type(format: &str) -> &'static str {
    match format {
        "parquet" => "application/vnd.apache.parquet",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "json" => "application/json",
        "ndjson" => "application/x-ndjson",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "h5" => "application/x-hdf5",
        "xml" => "application/xml",
        _ => "text/plain",
    }
}

fn opt<'a>(options: &'a Value, key: &str) -> Option<&'a str> {
    options[key].as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// A delimiter as written in a form (`\t`, `tab`, `|`, `;`).
fn delimiter(text: &str) -> String {
    match text {
        "\\t" | "tab" | "TAB" => "\t".into(),
        "pipe" => "|".into(),
        "space" => " ".into(),
        other => other.to_string(),
    }
}

fn path_list(paths: &[String]) -> String {
    if paths.len() == 1 {
        literal(&paths[0])
    } else {
        format!("[{}]", paths.iter().map(|p| literal(p)).collect::<Vec<_>>().join(", "))
    }
}

/// How a format is read.
#[derive(Debug, Clone, PartialEq)]
pub enum Reader {
    /// A DuckDB table function call (`read_csv(...)`) over the local files.
    Duck(String),
    /// Read in Rust (H5, XML, JSON at a record path), then loaded.
    Rust,
}

/// The DuckDB reader of `format` over local `paths` with the form's
/// `options`; `Reader::Rust` for what Rust reads.
pub fn reader(format: &str, paths: &[String], options: &Value) -> Result<Reader, String> {
    let files = path_list(paths);
    let many = if paths.len() > 1 { ", union_by_name = true, filename = false" } else { "" };
    Ok(match format {
        "csv" | "tsv" | "dat" | "txt" => {
            let mut args = vec![files, "auto_detect = true".into()];
            let delim = opt(options, "delimiter").map(delimiter).or_else(|| (format == "tsv").then(|| "\t".to_string()));
            if let Some(d) = delim {
                args.push(format!("delim = {}", literal(&d)));
            }
            if let Some(h) = options["header"].as_bool() {
                args.push(format!("header = {h}"));
            }
            if let Some(n) = options["skipRows"].as_u64().filter(|n| *n > 0) {
                args.push(format!("skip = {n}"));
            }
            if let Some(q) = opt(options, "quote") {
                args.push(format!("quote = {}", literal(q)));
            }
            if let Some(e) = opt(options, "encoding") {
                let e = match e.to_lowercase().as_str() {
                    "latin1" | "latin-1" | "iso-8859-1" | "windows-1252" | "cp1252" => "latin-1",
                    "utf16" | "utf-16" => "utf-16",
                    _ => "utf-8",
                };
                args.push(format!("encoding = {}", literal(e)));
            }
            if let Some(f) = opt(options, "dateFormat") {
                args.push(format!("dateformat = {}", literal(f)));
            }
            if let Some(f) = opt(options, "timestampFormat") {
                args.push(format!("timestampformat = {}", literal(f)));
            }
            Reader::Duck(format!("read_csv({}{many})", args.join(", ")))
        }
        "fixed" => {
            let widths = fixed_widths(options)?;
            let fields: Vec<String> = widths
                .iter()
                .map(|(name, start, width)| format!("nullif(trim(substr(line, {}, {width})), '') AS {}", start + 1, ident(name)))
                .collect();
            // one VARCHAR per line: a delimiter no text file holds
            let lines = format!(
                "read_csv({files}, columns = {{'line': 'VARCHAR'}}, header = false, delim = '\\x1E', quote = '', escape = ''{many})"
            );
            let skip = options["skipRows"].as_u64().unwrap_or(0);
            let skip = if skip > 0 { format!(" OFFSET {skip}") } else { String::new() };
            Reader::Duck(format!("(SELECT {} FROM {lines} WHERE trim(line) <> ''{skip})", fields.join(", ")))
        }
        "parquet" => Reader::Duck(format!("read_parquet({files}{})", if paths.len() > 1 { ", union_by_name = true" } else { "" })),
        "json" | "ndjson" if opt(options, "recordPath").is_none() => {
            let shape = if format == "ndjson" { "newline_delimited" } else { "auto" };
            Reader::Duck(format!("read_json({files}, format = '{shape}'{})", if paths.len() > 1 { ", union_by_name = true" } else { "" }))
        }
        "xlsx" => {
            if paths.len() > 1 {
                return Err("XLSX: read one workbook at a time".into());
            }
            let mut args = vec![files];
            if let Some(s) = opt(options, "sheet") {
                args.push(format!("sheet = {}", literal(s)));
            }
            if let Some(h) = options["header"].as_bool() {
                args.push(format!("header = {h}"));
            }
            if let Some(r) = opt(options, "range") {
                args.push(format!("range = {}", literal(r)));
            }
            Reader::Duck(format!("read_xlsx({})", args.join(", ")))
        }
        "json" | "ndjson" | "h5" | "xml" => Reader::Rust,
        other => return Err(format!("Unknown format {other}")),
    })
}

/// `[{name, start, width}]` (start from 0) of a fixed-width file.
pub fn fixed_widths(options: &Value) -> Result<Vec<(String, u64, u64)>, String> {
    let mut out = Vec::new();
    let mut next = 0;
    for f in options["fixedWidths"].as_array().into_iter().flatten() {
        let name = f["name"].as_str().unwrap_or("").trim().to_string();
        let width = f["width"].as_u64().or_else(|| f["width"].as_str().and_then(|w| w.parse().ok())).unwrap_or(0);
        let start = f["start"].as_u64().or_else(|| f["start"].as_str().and_then(|w| w.parse().ok())).unwrap_or(next);
        if name.is_empty() || width == 0 {
            return Err("Fixed width: each field has a name and a width".into());
        }
        next = start + width;
        out.push((name, start, width));
    }
    if out.is_empty() {
        return Err("Fixed width: describe the fields (name and width)".into());
    }
    Ok(out)
}

/// The DuckDB `COPY` of `select` into the local file `path`, or `None` when
/// Rust writes the format.
pub fn copy_sql(select: &str, path: &str, format: &str, options: &Value, compression: &str) -> Option<String> {
    let to = literal(path);
    let delim = |default: &str| literal(&opt(options, "delimiter").map(delimiter).unwrap_or_else(|| default.to_string()));
    let header = options["header"].as_bool().unwrap_or(true);
    Some(match format {
        "parquet" => {
            let c = match compression {
                "" | "zstd" => "zstd",
                "snappy" => "snappy",
                "gzip" => "gzip",
                _ => "uncompressed",
            };
            format!("COPY ({select}) TO {to} (FORMAT parquet, COMPRESSION {c}, ROW_GROUP_SIZE 122880)")
        }
        "csv" => format!("COPY ({select}) TO {to} (FORMAT csv, HEADER {header}, DELIMITER {})", delim(",")),
        "tsv" => format!("COPY ({select}) TO {to} (FORMAT csv, HEADER {header}, DELIMITER {})", delim("\t")),
        "dat" => format!("COPY ({select}) TO {to} (FORMAT csv, HEADER {header}, DELIMITER {})", delim("|")),
        "json" => format!("COPY ({select}) TO {to} (FORMAT json, ARRAY true)"),
        "ndjson" => format!("COPY ({select}) TO {to} (FORMAT json)"),
        "xlsx" => format!("COPY ({select}) TO {to} (FORMAT xlsx, HEADER {header})"),
        _ => return None,
    })
}

// ---- JSON and XML records -------------------------------------------------

/// The value at a dotted `path` (`data.items`), or the whole value.
pub fn at_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut v = value;
    for part in path.split(['.', '/']).filter(|p| !p.is_empty()) {
        v = match v {
            Value::Object(m) => m.get(part)?,
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(v)
}

/// The records of a JSON document at `path`: each object of the list there
/// (a single object is one record; scalars become `{value}`).
pub fn json_records(value: &Value, path: &str) -> Result<Vec<Map<String, Value>>, String> {
    let found = at_path(value, path).ok_or_else(|| format!("Nothing at {path} in the JSON"))?;
    let items: Vec<&Value> = match found {
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    };
    Ok(items
        .into_iter()
        .map(|v| match v {
            Value::Object(m) => m.clone(),
            other => Map::from_iter([("value".to_string(), other.clone())]),
        })
        .collect())
}

/// A text from XML as the JSON value it looks like (numbers, booleans).
fn typed(text: &str) -> Value {
    let t = text.trim();
    if t.is_empty() {
        return Value::Null;
    }
    if let Ok(i) = t.parse::<i64>() {
        if !(t.len() > 1 && t.starts_with('0') && !t.starts_with("0.")) {
            return Value::from(i);
        }
    }
    if let Ok(f) = t.parse::<f64>() {
        if f.is_finite() && !t.starts_with('0') || t.starts_with("0.") {
            return serde_json::Number::from_f64(f).map(Value::Number).unwrap_or_else(|| Value::String(t.into()));
        }
    }
    match t {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::String(text.to_string()),
    }
}

/// The records of an XML document: each element at `path` (`orders/order`;
/// empty = the children of the root) is a row of its attributes and of its
/// children's text (deeper elements joined with `_`).
pub fn xml_records(text: &str, path: &str) -> Result<Vec<Map<String, Value>>, String> {
    use xmlparser::{ElementEnd, Token, Tokenizer};
    let target: Vec<&str> = path.split(['/', '.']).filter(|p| !p.is_empty()).collect();
    let mut stack: Vec<String> = Vec::new();
    let mut records = Vec::new();
    // the open record: its depth, its fields, and the names below it
    let mut current: Option<(usize, Map<String, Value>)> = None;
    let mut text_buf = String::new();
    let is_target = |stack: &[String]| -> bool {
        if target.is_empty() {
            stack.len() == 2
        } else {
            stack.len() >= target.len() && stack[stack.len() - target.len()..].iter().map(String::as_str).eq(target.iter().copied())
        }
    };
    for token in Tokenizer::from(text) {
        let token = token.map_err(|e| format!("XML: {e}"))?;
        match token {
            Token::ElementStart { local, .. } => {
                stack.push(local.as_str().to_string());
                text_buf.clear();
                if current.is_none() && is_target(&stack) {
                    current = Some((stack.len(), Map::new()));
                }
            }
            Token::Attribute { local, value, .. } => {
                if let Some((depth, fields)) = &mut current {
                    let name = field_name(&stack[*depth - 1..], local.as_str());
                    fields.insert(name, typed(&unescape(value.as_str())));
                }
            }
            Token::Text { text } | Token::Cdata { text, .. } => {
                if current.is_some() {
                    text_buf.push_str(&unescape(text.as_str()));
                }
            }
            Token::ElementEnd { end, .. } => {
                let closing = !matches!(end, ElementEnd::Open);
                if !closing {
                    continue;
                }
                if let Some((depth, fields)) = &mut current {
                    if stack.len() > *depth && !text_buf.trim().is_empty() {
                        let name = stack[*depth..].join("_");
                        fields.insert(name, typed(&text_buf));
                    } else if stack.len() == *depth && !text_buf.trim().is_empty() && fields.is_empty() {
                        fields.insert("value".into(), typed(&text_buf));
                    }
                    text_buf.clear();
                    if stack.len() == *depth {
                        records.push(std::mem::take(fields));
                        current = None;
                    }
                }
                stack.pop();
            }
            _ => {}
        }
    }
    Ok(records)
}

fn field_name(below: &[String], attribute: &str) -> String {
    if below.len() <= 1 {
        attribute.to_string()
    } else {
        format!("{}_{attribute}", below[1..].join("_"))
    }
}

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let Some(end) = after.find(';') else {
            out.push_str(after);
            return out;
        };
        let entity = &after[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&after[..=end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

pub fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// An XML element name from a column name.
pub fn element_name(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' }).collect();
    if out.is_empty() || !out.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') || out.to_lowercase().starts_with("xml") {
        out.insert(0, '_');
    }
    out
}

// ---- columns read or written in Rust --------------------------------------

/// A column of values, typed.
#[derive(Debug, Clone, PartialEq)]
pub enum Column {
    Float(Vec<Option<f64>>),
    Int(Vec<Option<i64>>),
    Bool(Vec<Option<bool>>),
    Text(Vec<Option<String>>),
}

impl Column {
    pub fn len(&self) -> usize {
        match self {
            Column::Float(v) => v.len(),
            Column::Int(v) => v.len(),
            Column::Bool(v) => v.len(),
            Column::Text(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn duck_type(&self) -> &'static str {
        match self {
            Column::Float(_) => "DOUBLE",
            Column::Int(_) => "BIGINT",
            Column::Bool(_) => "BOOLEAN",
            Column::Text(_) => "VARCHAR",
        }
    }
}

/// The columns of an H5 file: the dataset `dataset` names (1-D: one column;
/// 2-D: one per column), or every 1-D dataset of the group it names (the
/// root when empty) that has the length of the first.
pub fn read_h5(bytes: Vec<u8>, dataset: &str) -> Result<Vec<(String, Column)>, String> {
    let file = hdf5_reader::Hdf5File::from_vec(bytes).map_err(|e| format!("H5: {e}"))?;
    let path = if dataset.trim().is_empty() { "/".to_string() } else if dataset.starts_with('/') { dataset.to_string() } else { format!("/{dataset}") };
    if path != "/" {
        if let Ok(d) = file.dataset(&path) {
            let name = path.rsplit('/').next().unwrap_or("value").to_string();
            return dataset_columns(&d, &name);
        }
    }
    let group = if path == "/" { file.root_group() } else { file.group(&path) }.map_err(|e| format!("H5: no dataset or group {path} ({e})"))?;
    let mut out: Vec<(String, Column)> = Vec::new();
    for d in group.datasets().map_err(|e| format!("H5: {e}"))? {
        if d.ndim() != 1 {
            continue;
        }
        let name = d.name().rsplit('/').next().unwrap_or("value").to_string();
        let Ok(mut columns) = dataset_columns(&d, &name) else { continue };
        let (n, c) = columns.remove(0);
        if out.first().is_some_and(|(_, first)| first.len() != c.len()) {
            continue;
        }
        out.push((n, c));
    }
    if out.is_empty() {
        return Err(format!("H5: {path} holds no 1-D dataset of numbers or text; name a dataset"));
    }
    Ok(out)
}

fn dataset_columns(d: &hdf5_reader::Dataset, name: &str) -> Result<Vec<(String, Column)>, String> {
    use hdf5_reader::Datatype;
    let shape = d.shape().to_vec();
    let fail = |e: hdf5_reader::error::Error| format!("H5 {name}: {e}");
    let values: Column = match d.dtype() {
        Datatype::FloatingPoint { size: 4, .. } => Column::Float(d.read_array::<f32>().map_err(fail)?.iter().map(|v| Some(*v as f64)).collect()),
        Datatype::FloatingPoint { .. } => Column::Float(d.read_array::<f64>().map_err(fail)?.iter().map(|v| Some(*v)).collect()),
        Datatype::FixedPoint { size, signed, .. } => match (size, signed) {
            (1, true) => Column::Int(d.read_array::<i8>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (1, false) => Column::Int(d.read_array::<u8>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (2, true) => Column::Int(d.read_array::<i16>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (2, false) => Column::Int(d.read_array::<u16>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (4, true) => Column::Int(d.read_array::<i32>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (4, false) => Column::Int(d.read_array::<u32>().map_err(fail)?.iter().map(|v| Some(*v as i64)).collect()),
            (8, false) => Column::Int(d.read_array::<u64>().map_err(fail)?.iter().map(|v| i64::try_from(*v).ok()).collect()),
            _ => Column::Int(d.read_array::<i64>().map_err(fail)?.iter().map(|v| Some(*v)).collect()),
        },
        Datatype::String { .. } | Datatype::VarLen { .. } => Column::Text(d.read_strings().map_err(fail)?.into_iter().map(Some).collect()),
        _ => return Err(format!("H5 {name}: only numbers and text are read (compound datasets: name a field dataset)")),
    };
    match shape.len() {
        0 | 1 => Ok(vec![(name.to_string(), values)]),
        2 => {
            let (rows, cols) = (shape[0] as usize, shape[1] as usize);
            let pick = |j: usize| -> Column {
                match &values {
                    Column::Float(v) => Column::Float((0..rows).map(|i| v[i * cols + j]).collect()),
                    Column::Int(v) => Column::Int((0..rows).map(|i| v[i * cols + j]).collect()),
                    Column::Bool(v) => Column::Bool((0..rows).map(|i| v[i * cols + j]).collect()),
                    Column::Text(v) => Column::Text((0..rows).map(|i| v[i * cols + j].clone()).collect()),
                }
            };
            Ok((0..cols).map(|j| (format!("{name}_{j}"), pick(j))).collect())
        }
        n => Err(format!("H5 {name} has {n} dimensions: 1 or 2 are read")),
    }
}

/// An H5 file with one dataset per column (chunked, deflated), the column
/// names in the `columns` attribute; nulls are NaN for numbers, the empty
/// text for text, and 0 for integers (listed in each dataset's `null_rows`
/// count).
pub fn write_h5(columns: &[(String, Column)], attributes: &BTreeMap<String, String>) -> Result<Vec<u8>, String> {
    use hdf5_writer::{AttributeBuilder, DatasetBuilder, FilterDescription, Hdf5Builder, WriteOptions};
    let rows = columns.first().map(|(_, c)| c.len()).unwrap_or(0) as u64;
    let chunk = rows.clamp(1, 65_536);
    let deflate = || FilterDescription { id: 1, name: None, client_data: vec![4] };
    let mut builder = Hdf5Builder::new();
    let mut used = std::collections::BTreeSet::new();
    for (name, column) in columns {
        let mut dataset_name: String = name.chars().map(|c| if c == '/' || c == '.' && name.len() == 1 { '_' } else { c }).collect();
        if dataset_name.is_empty() {
            dataset_name = "_".into();
        }
        while !used.insert(dataset_name.clone()) {
            dataset_name.push('_');
        }
        let nulls = |n: usize| AttributeBuilder::scalar("null_rows", n as u64);
        let fail = |e: hdf5_writer::Error| format!("H5 {name}: {e}");
        let d = match column {
            Column::Float(v) => {
                let n = v.iter().filter(|x| x.is_none()).count();
                let data: Vec<f64> = v.iter().map(|x| x.unwrap_or(f64::NAN)).collect();
                DatasetBuilder::typed_data(dataset_name.as_str(), vec![rows], &data).map_err(fail)?.attribute(nulls(n).map_err(fail)?)
            }
            Column::Int(v) => {
                let n = v.iter().filter(|x| x.is_none()).count();
                let data: Vec<i64> = v.iter().map(|x| x.unwrap_or(0)).collect();
                DatasetBuilder::typed_data(dataset_name.as_str(), vec![rows], &data).map_err(fail)?.attribute(nulls(n).map_err(fail)?)
            }
            Column::Bool(v) => {
                let n = v.iter().filter(|x| x.is_none()).count();
                let data: Vec<u8> = v.iter().map(|x| x.map(u8::from).unwrap_or(0)).collect();
                DatasetBuilder::typed_data(dataset_name.as_str(), vec![rows], &data).map_err(fail)?.attribute(nulls(n).map_err(fail)?)
            }
            Column::Text(v) => {
                let data: Vec<&str> = v.iter().map(|x| x.as_deref().unwrap_or("")).collect();
                DatasetBuilder::vlen_string_data(dataset_name.as_str(), vec![rows], &data).map_err(fail)?
            }
        };
        let d = if rows > 0 && !matches!(column, Column::Text(_)) { d.chunked(vec![chunk]).filter(deflate()) } else { d };
        builder = builder.dataset(d);
    }
    let names: Vec<&str> = columns.iter().map(|(n, _)| n.as_str()).collect();
    if !names.is_empty() {
        builder = builder.attribute(AttributeBuilder::vlen_strings("columns", &names).map_err(|e| e.to_string())?);
    }
    for (k, v) in attributes {
        builder = builder.attribute(AttributeBuilder::fixed_string(k.as_str(), v));
    }
    let plan = builder.into_plan().map_err(|e| format!("H5: {e}"))?;
    plan.encode(WriteOptions::default()).map_err(|e| format!("H5: {e}"))
}

/// An XML document: `<rows><row><column>value</column>...</row></rows>`.
pub fn write_xml(names: &[String], rows: impl Iterator<Item = Vec<Option<String>>>, options: &Value) -> Vec<u8> {
    let root = element_name(opt(options, "rootElement").unwrap_or("rows"));
    let row = element_name(opt(options, "rowElement").unwrap_or("row"));
    let tags: Vec<String> = names.iter().map(|n| element_name(n)).collect();
    let mut out = Cursor::new(Vec::new());
    use std::io::Write;
    let _ = write!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root}>\n");
    for values in rows {
        let _ = write!(out, "  <{row}>");
        for (tag, value) in tags.iter().zip(values) {
            match value {
                Some(v) => {
                    let _ = write!(out, "<{tag}>{}</{tag}>", escape_xml(&v));
                }
                None => {
                    let _ = write!(out, "<{tag}/>");
                }
            }
        }
        let _ = writeln!(out, "</{row}>");
    }
    let _ = writeln!(out, "</{root}>");
    out.into_inner()
}

/// One line per row, each value padded (or cut) to its field's width.
pub fn write_fixed(widths: &[(String, u64, u64)], rows: impl Iterator<Item = Vec<Option<String>>>) -> Vec<u8> {
    let mut out = Vec::new();
    for values in rows {
        let mut line = String::new();
        for ((_, start, width), value) in widths.iter().zip(values) {
            while (line.chars().count() as u64) < *start {
                line.push(' ');
            }
            let text: String = value.unwrap_or_default().replace(['\n', '\r'], " ");
            let cut: String = text.chars().take(*width as usize).collect();
            let pad = *width as usize - cut.chars().count();
            line.push_str(&cut);
            line.extend(std::iter::repeat_n(' ', pad));
        }
        out.extend_from_slice(line.trim_end().as_bytes());
        out.push(b'\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_come_from_extensions() {
        assert_eq!(by_extension("x.DAT"), "dat");
        assert_eq!(by_extension("a/b.csv.gz"), "csv");
        assert_eq!(by_extension("cube.hdf5"), "h5");
        assert_eq!(by_extension("events.jsonl"), "ndjson");
    }

    #[test]
    fn delimited_text_is_read_by_duckdb_with_its_options() {
        let r = reader("dat", &["/w/a.dat".into()], &json!({ "delimiter": "|", "header": true, "encoding": "latin1" })).unwrap();
        assert_eq!(r, Reader::Duck("read_csv('/w/a.dat', auto_detect = true, delim = '|', header = true, encoding = 'latin-1')".into()));
        let r = reader("csv", &["/w/a.csv".into(), "/w/b.csv".into()], &json!({})).unwrap();
        assert_eq!(r, Reader::Duck("read_csv(['/w/a.csv', '/w/b.csv'], auto_detect = true, union_by_name = true, filename = false)".into()));
        assert_eq!(reader("h5", &["/w/x.h5".into()], &json!({})).unwrap(), Reader::Rust);
        assert_eq!(reader("json", &["/w/x.json".into()], &json!({ "recordPath": "data" })).unwrap(), Reader::Rust);
    }

    #[test]
    fn fixed_width_fields_follow_each_other() {
        let w = fixed_widths(&json!({ "fixedWidths": [{ "name": "id", "width": 4 }, { "name": "name", "width": 10 }] })).unwrap();
        assert_eq!(w, vec![("id".into(), 0, 4), ("name".into(), 4, 10)]);
        let Reader::Duck(sql) = reader("fixed", &["/w/f.txt".into()], &json!({ "fixedWidths": [{ "name": "id", "width": 4 }] })).unwrap() else { panic!() };
        assert!(sql.contains("nullif(trim(substr(line, 1, 4)), '') AS \"id\""), "{sql}");
        let text = write_fixed(&w, vec![vec![Some("7".into()), Some("Ana".into())], vec![Some("12345".into()), None]].into_iter());
        assert_eq!(String::from_utf8(text).unwrap(), "7   Ana\n1234\n");
    }

    #[test]
    fn copy_writes_compressed_parquet_and_headed_csv() {
        assert_eq!(
            copy_sql("SELECT 1", "/w/o.parquet", "parquet", &json!({}), "").unwrap(),
            "COPY (SELECT 1) TO '/w/o.parquet' (FORMAT parquet, COMPRESSION zstd, ROW_GROUP_SIZE 122880)"
        );
        assert_eq!(copy_sql("SELECT 1", "/w/o.dat", "dat", &json!({}), "").unwrap(), "COPY (SELECT 1) TO '/w/o.dat' (FORMAT csv, HEADER true, DELIMITER '|')");
        assert!(copy_sql("SELECT 1", "/w/o.h5", "h5", &json!({}), "").is_none());
    }

    #[test]
    fn xml_records_take_attributes_and_children() {
        let xml = r#"<?xml version="1.0"?><orders><order id="1"><region>Sul</region><total>10.5</total><ship><city>Porto &amp; Co</city></ship></order><order id="2"><region>Norte</region></order></orders>"#;
        let rows = xml_records(xml, "order").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(Value::Object(rows[0].clone()), json!({ "id": 1, "region": "Sul", "total": 10.5, "ship_city": "Porto & Co" }));
        assert_eq!(xml_records(xml, "").unwrap().len(), 2);
    }

    #[test]
    fn json_records_at_a_path() {
        let v = json!({ "data": { "items": [{ "a": 1 }, 2] } });
        let rows = json_records(&v, "data.items").unwrap();
        assert_eq!(Value::Object(rows[1].clone()), json!({ "value": 2 }));
        assert!(json_records(&v, "nope").is_err());
    }

    #[test]
    fn h5_written_is_read_back_column_by_column() {
        let columns = vec![
            ("t".to_string(), Column::Int(vec![Some(1), Some(2), None])),
            ("value".to_string(), Column::Float(vec![Some(0.5), None, Some(2.5)])),
            ("name".to_string(), Column::Text(vec![Some("a".into()), None, Some("c".into())])),
        ];
        let bytes = write_h5(&columns, &BTreeMap::from([("source".to_string(), "pipeline".to_string())])).unwrap();
        assert_eq!(&bytes[..8], b"\x89HDF\r\n\x1a\n");
        let back = read_h5(bytes, "").unwrap();
        let names: Vec<&str> = back.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names.len(), 3);
        let t = back.iter().find(|(n, _)| n == "t").unwrap();
        assert_eq!(t.1, Column::Int(vec![Some(1), Some(2), Some(0)]));
        let name = back.iter().find(|(n, _)| n == "name").unwrap();
        assert_eq!(name.1, Column::Text(vec![Some("a".into()), Some("".into()), Some("c".into())]));
    }

    #[test]
    fn xml_output_escapes_text_and_names() {
        let out = write_xml(&["a b".into(), "1st".into()], vec![vec![Some("x<y".into()), None]].into_iter(), &json!({}));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("<row><a_b>x&lt;y</a_b><_1st/></row>"), "{text}");
    }
}
