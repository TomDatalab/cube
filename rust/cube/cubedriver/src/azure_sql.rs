//! The statements an Azure Storage connection runs on its query connection
//! (a ClickHouse one, such as SofiaDB), rewritten before they go:
//!
//! * `azureBlobStorage('<container>', '<path>', …)` gets the account's
//!   credential as its first argument (a connection string with a short-lived
//!   SAS, or the access key): the statement never carries it;
//! * `h5_ls('<container>', '<path.h5>')` becomes the rows of what the HDF5 file
//!   holds, read here from its header, inlined with `values(…)`.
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
                    while let Some((value, after)) = literal(sql, at) {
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
