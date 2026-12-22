//! The catalog of REST connectors (`connectors.json`): what each one reads,
//! how it logs in and how its pages follow one another.
//!
//! Text values are templates: `${name}` is a setting of the connection (its
//! `key`), or one of the values the engine gives ([`BUILTINS`]). `{` alone
//! is plain text, so a GraphQL query is written as it is.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

/// The values every template may use besides the settings: the start of
/// the window read (`since`, `days` ago), the time of the request (`now`),
/// the item of a table per item, the id of a parent record (`each`), the
/// next page's cursor and the rows read at most.
pub const BUILTINS: &[&str] = &[
    "since", "since_date", "since_epoch", "since_ms", "since_compact", "now", "now_date", "now_epoch", "now_ms",
    "now_compact", "yesterday", "recent_epoch", "days", "item", "each", "cursor", "offset", "page", "max_rows", "token",
];

/// A placeholder's name without its prefix: `raw:` (not encoded in a
/// path) or `num:` (a number in a JSON body).
pub fn bare(name: &str) -> &str {
    name.strip_prefix("raw:").or_else(|| name.strip_prefix("num:")).unwrap_or(name)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connector {
    /// `CUBEJS_DB_TYPE` and the schema of the tables (`hubspot`).
    pub id: String,
    pub title: String,
    /// The Data Source category (`crm`, `security`...).
    pub category: String,
    /// The logo: a monogram on this colour.
    pub color: String,
    pub mono: String,
    /// The form's instructions (HTML).
    #[serde(default)]
    pub docs: String,
    /// The API's root (a template): paths are added to it.
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub auth: AuthSpec,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Sent with every call (templates).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Where a page's records are (JSON pointer; `""` the whole answer).
    #[serde(default)]
    pub records: Option<String>,
    #[serde(default)]
    pub pagination: Option<Paging>,
    pub tables: Vec<Table>,
    /// A connector the engine reads with code of its own (`kafka`,
    /// `kinesis`, `pubsub`, `pulsar`, `crowdstrike`, `amplitude`).
    #[serde(default)]
    pub special: Option<String>,
    /// The `Retry-After` free wait between pages, in milliseconds.
    #[serde(default)]
    pub pause_ms: u64,
    /// An API that answers 200 with a failure in the body: the value at
    /// `pointer` must be `equals`, or the call fails with the `message`.
    #[serde(default)]
    pub success: Option<Success>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Success {
    pub pointer: String,
    pub equals: serde_json::Value,
    #[serde(default)]
    pub message: Option<String>,
    /// Codes that mean "try again later": asked again like a 429.
    #[serde(default)]
    pub retry: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    /// The table's name; `${item}` in a table per item.
    pub name: String,
    /// The setting whose comma-separated values make one table each.
    #[serde(default)]
    pub items: Option<String>,
    /// Added to the base; a full URL when it starts with `http` (or is
    /// `${each}`, a URL a parent record gave).
    #[serde(default)]
    pub path: String,
    #[serde(default = "get")]
    pub method: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<Value>,
    #[serde(default)]
    pub form: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub records: Option<String>,
    #[serde(default)]
    pub pagination: Option<Paging>,
    /// One call per parent record (or per value of a setting).
    #[serde(default)]
    pub each: Option<Each>,
    /// `json` (default) or `ndjson` (one record per line).
    #[serde(default)]
    pub format: Option<String>,
    /// Only read when this setting has a value.
    #[serde(default)]
    pub needs: Option<String>,
    /// Read only as the parent of another table, not a table itself.
    #[serde(default)]
    pub hidden: bool,
}

fn get() -> String {
    "get".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Each {
    /// The parent table, read first.
    #[serde(default)]
    pub table: Option<String>,
    /// The JSON pointer of the id in a parent record (`/id`).
    #[serde(default)]
    pub field: Option<String>,
    /// A setting of comma-separated values instead of a parent table.
    #[serde(default)]
    pub setting: Option<String>,
    /// Parents read at most (200).
    #[serde(default)]
    pub max: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Paging {
    /// One page.
    None,
    /// The next page's URL is in the answer.
    NextUrl { from: String },
    /// The next page's URL is in the `Link` header (`rel="next"`).
    LinkHeader,
    /// A cursor from the answer goes into a query parameter.
    Cursor {
        param: String,
        from: String,
        #[serde(default)]
        more: Option<String>,
    },
    /// Page numbers.
    Page {
        param: String,
        #[serde(default = "one")]
        start: u64,
        #[serde(default)]
        size_param: Option<String>,
        #[serde(default = "hundred")]
        size: u64,
        #[serde(default)]
        more: Option<String>,
    },
    /// Row offsets.
    Offset {
        param: String,
        #[serde(default)]
        start: u64,
        #[serde(default)]
        size_param: Option<String>,
        #[serde(default = "hundred")]
        size: u64,
        #[serde(default)]
        more: Option<String>,
    },
    /// A cursor from the answer goes into the body (`"${cursor}"`): JSON
    /// APIs searched with POST and GraphQL.
    BodyCursor {
        from: String,
        #[serde(default)]
        more: Option<String>,
        /// The first call leaves the cursor's key out instead of null.
        #[serde(default)]
        omit_first: bool,
        /// The body of the calls after the first, when it differs.
        #[serde(default)]
        next_body: Option<Value>,
        /// Where the records of those calls are.
        #[serde(default)]
        next_records: Option<String>,
        /// Where the cursor of those calls is.
        #[serde(default)]
        next_from: Option<String>,
    },
}

fn one() -> u64 {
    1
}

fn hundred() -> u64 {
    100
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AuthSpec {
    #[default]
    None,
    /// `Authorization: Bearer <token>`.
    Bearer { token: String },
    /// HTTP Basic.
    Basic { user: String, password: String },
    /// A header of its own (`Authorization: SSWS ${token}`).
    Header { name: String, value: String },
    /// A query parameter.
    Query { name: String, value: String },
    /// OAuth 2.0 client credentials.
    OauthClientCredentials {
        token_url: String,
        client_id: String,
        client_secret: String,
        #[serde(default)]
        scope: Option<String>,
        /// The client in HTTP Basic, not in the form.
        #[serde(default)]
        basic: bool,
        /// The request as JSON, not a form.
        #[serde(default)]
        json: bool,
        /// GET with the values in the query (Marketo).
        #[serde(default)]
        get: bool,
        #[serde(default)]
        extra: BTreeMap<String, String>,
        /// The header that carries it (`Bearer ${token}`).
        #[serde(default)]
        header: Option<String>,
    },
    /// OAuth 2.0 refresh token; a rotated refresh token is kept.
    OauthRefresh {
        token_url: String,
        client_id: String,
        client_secret: String,
        refresh_token: String,
        #[serde(default)]
        basic: bool,
        #[serde(default)]
        extra: BTreeMap<String, String>,
        #[serde(default)]
        header: Option<String>,
    },
    /// A Google service account (with a user to act as, when delegated).
    GoogleServiceAccount {
        key: String,
        scopes: Vec<String>,
        #[serde(default)]
        subject: Option<String>,
    },
    /// A login call whose answer holds a session token.
    Session {
        url: String,
        #[serde(default = "post")]
        method: String,
        #[serde(default)]
        form: Option<BTreeMap<String, String>>,
        #[serde(default)]
        body: Option<Value>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        basic_user: Option<String>,
        #[serde(default)]
        basic_password: Option<String>,
        /// The JSON pointer of the token.
        token: String,
        /// The header that carries it and its value (`${token}`).
        header: String,
        value: String,
        /// The JSON pointer of the API root the login gives (Eloqua).
        #[serde(default)]
        base: Option<String>,
        /// Minutes a session lasts (25).
        #[serde(default)]
        minutes: Option<u64>,
    },
    /// Akamai EdgeGrid request signing.
    Edgegrid {
        client_token: String,
        client_secret: String,
        access_token: String,
    },
    /// Binance Web3 (`X-OC-*`): HMAC-SHA256, Base64, of timestamp, method,
    /// path with its query, and body.
    BinanceWeb3 {
        api_key: String,
        secret_key: String,
    },
    /// AWS Signature Version 4.
    Sigv4 {
        access_key: String,
        secret_key: String,
        region: String,
        service: String,
    },
}

fn post() -> String {
    "post".to_string()
}

/// The catalog's text.
pub const CATALOG_JSON: &str = include_str!("connectors.json");

/// Every connector of the catalog.
pub fn catalog() -> &'static [Connector] {
    static CATALOG: OnceLock<Vec<Connector>> = OnceLock::new();
    CATALOG.get_or_init(|| serde_json::from_str(CATALOG_JSON).unwrap_or_else(|e| panic!("connectors.json: {e}")))
}

/// The connector of `id`.
pub fn connector(id: &str) -> Option<&'static Connector> {
    catalog().iter().find(|c| c.id == id)
}

/// Every connector's id.
pub fn ids() -> Vec<&'static str> {
    catalog().iter().map(|c| c.id.as_str()).collect()
}

/// The variable of a connector's setting: `CUBEJS_DB_<ID>_<KEY>`.
pub fn env_var(id: &str, key: &str) -> String {
    let up = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect::<String>();
    format!("CUBEJS_DB_{}_{}", up(id), up(key))
}

/// The names `${...}` uses in `text`.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                out.push(after[..end].to_string());
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

fn texts_of(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| texts_of(v, out)),
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            out.push(k.clone());
            texts_of(v, out)
        }),
        _ => {}
    }
}

/// What is wrong with a connector of the catalog; empty when nothing is.
pub fn problems(c: &Connector) -> Vec<String> {
    let mut out = Vec::new();
    let mut texts: Vec<String> = vec![c.base.clone()];
    texts.extend(c.headers.values().cloned());
    match &c.auth {
        AuthSpec::None => {}
        AuthSpec::Bearer { token } => texts.push(token.clone()),
        AuthSpec::Basic { user, password } => texts.extend([user.clone(), password.clone()]),
        AuthSpec::Header { value, .. } | AuthSpec::Query { value, .. } => texts.push(value.clone()),
        AuthSpec::OauthClientCredentials { token_url, client_id, client_secret, scope, extra, header, .. } => {
            texts.extend([token_url.clone(), client_id.clone(), client_secret.clone()]);
            texts.extend(scope.iter().cloned());
            texts.extend(extra.values().cloned());
            texts.extend(header.iter().cloned());
        }
        AuthSpec::OauthRefresh { token_url, client_id, client_secret, refresh_token, extra, header, .. } => {
            texts.extend([token_url.clone(), client_id.clone(), client_secret.clone(), refresh_token.clone()]);
            texts.extend(extra.values().cloned());
            texts.extend(header.iter().cloned());
        }
        AuthSpec::GoogleServiceAccount { key, subject, .. } => {
            texts.push(key.clone());
            texts.extend(subject.iter().cloned());
        }
        AuthSpec::Session { url, form, body, headers, basic_user, basic_password, value, .. } => {
            texts.extend([url.clone(), value.clone()]);
            texts.extend(form.iter().flat_map(|f| f.values().cloned()));
            if let Some(b) = body {
                texts_of(b, &mut texts);
            }
            texts.extend(headers.values().cloned());
            texts.extend(basic_user.iter().cloned());
            texts.extend(basic_password.iter().cloned());
        }
        AuthSpec::Edgegrid { client_token, client_secret, access_token } => {
            texts.extend([client_token.clone(), client_secret.clone(), access_token.clone()])
        }
        AuthSpec::Sigv4 { access_key, secret_key, region, service } => {
            texts.extend([access_key.clone(), secret_key.clone(), region.clone(), service.clone()])
        }
        AuthSpec::BinanceWeb3 { api_key, secret_key } => texts.extend([api_key.clone(), secret_key.clone()]),
    }
    let keys: Vec<&str> = c.settings.iter().map(|s| s.key.as_str()).collect();
    if c.id.is_empty() || !c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_') {
        out.push(format!("{}: the id must be lower case letters, digits and _", c.id));
    }
    if !c.color.starts_with('#') || c.color.len() != 7 {
        out.push(format!("{}: color must be #rrggbb", c.id));
    }
    if c.mono.is_empty() || c.mono.chars().count() > 3 {
        out.push(format!("{}: mono must be 1 to 3 letters", c.id));
    }
    if c.tables.is_empty() {
        out.push(format!("{}: no tables", c.id));
    }
    if c.special.is_none() && c.base.is_empty() && c.tables.iter().any(|t| !t.path.starts_with("http") && !t.path.starts_with("${")) {
        out.push(format!("{}: no base URL", c.id));
    }
    let mut names = std::collections::HashSet::new();
    for t in &c.tables {
        if !names.insert(t.name.clone()) {
            out.push(format!("{}: table {} twice", c.id, t.name));
        }
        if t.name.contains("${") != t.items.is_some() {
            out.push(format!("{}.{}: ${{item}} in a name goes with items, and items with it", c.id, t.name));
        }
        for k in [&t.items, &t.needs].into_iter().flatten() {
            if !keys.contains(&k.as_str()) {
                out.push(format!("{}.{}: no setting {k}", c.id, t.name));
            }
        }
        if !["get", "post"].contains(&t.method.as_str()) {
            out.push(format!("{}.{}: method {}", c.id, t.name, t.method));
        }
        if let Some(e) = &t.each {
            match (&e.table, &e.field, &e.setting) {
                (Some(parent), Some(_), None) => {
                    if !c.tables.iter().any(|p| &p.name == parent) || parent == &t.name {
                        out.push(format!("{}.{}: no parent table {parent}", c.id, t.name));
                    }
                }
                (None, None, Some(s)) if keys.contains(&s.as_str()) => {}
                _ => out.push(format!("{}.{}: each needs table and field, or a setting", c.id, t.name)),
            }
        }
        texts.push(t.path.clone());
        texts.push(t.name.clone());
        texts.extend(t.query.values().cloned());
        texts.extend(t.headers.values().cloned());
        texts.extend(t.form.iter().flat_map(|f| f.values().cloned()));
        if let Some(b) = &t.body {
            texts_of(b, &mut texts);
        }
        if let Some(Paging::BodyCursor { next_body: Some(b), .. }) = &t.pagination {
            texts_of(b, &mut texts);
        }
        if let Some(f) = &t.format {
            if !["json", "ndjson"].contains(&f.as_str()) {
                out.push(format!("{}.{}: format {f}", c.id, t.name));
            }
        }
    }
    for text in &texts {
        for p in placeholders(text) {
            let p = bare(&p).to_string();
            if !keys.contains(&p.as_str()) && !BUILTINS.contains(&p.as_str()) {
                out.push(format!("{}: ${{{p}}} is no setting", c.id));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    for s in &c.settings {
        if !seen.insert(s.key.as_str()) {
            out.push(format!("{}: setting {} twice", c.id, s.key));
        }
        if ["max_rows", "refresh_minutes", "days"].contains(&s.key.as_str()) {
            out.push(format!("{}: {} is a setting of every connector", c.id, s.key));
        }
    }
    out
}
