//! How a REST connector logs in: the kinds of [`AuthSpec`].
//!
//! A token (OAuth, a session, a Google service account) is kept until it
//! expires or an answer says 401; a rotated OAuth refresh token is written
//! next to the cache (mode 0600), so it survives a restart.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use super::catalog::AuthSpec;
use super::{Call, Vars};
use crate::error::{DriverError, Result};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
struct Granted {
    header: Option<(String, String)>,
    base: Option<String>,
    until: Option<Instant>,
}

pub(super) struct Auth {
    spec: &'static AuthSpec,
    label: &'static str,
    http: reqwest::Client,
    kept: Mutex<Option<Granted>>,
    /// Where a rotated refresh token is kept.
    rotated: PathBuf,
    /// Tests: every URL's origin made this one.
    pub(super) redirect: Option<String>,
}

pub(super) fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// RFC 3986 encoding of everything but the unreserved characters.
pub(super) fn aws_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Auth {
    pub(super) fn new(spec: &'static AuthSpec, label: &'static str, http: reqwest::Client, rotated: PathBuf) -> Self {
        Self { spec, label, http, kept: Mutex::new(None), rotated, redirect: None }
    }

    fn error(&self, message: impl std::fmt::Display) -> DriverError {
        DriverError::Connection { pool_name: self.label.to_string(), message: format!("{}: {message}", self.label) }
    }

    /// Whether the credential is a token that a 401 may have outlived.
    pub(super) fn renews(&self) -> bool {
        matches!(
            self.spec,
            AuthSpec::OauthClientCredentials { .. }
                | AuthSpec::OauthRefresh { .. }
                | AuthSpec::GoogleServiceAccount { .. }
                | AuthSpec::Session { .. }
        )
    }

    /// Logs in (when the kind does) and says where the API is, if the
    /// login said it.
    pub(super) async fn base(&self, vars: &Vars, fresh: bool) -> Result<Option<String>> {
        Ok(self.granted(vars, fresh).await?.and_then(|g| g.base))
    }

    /// Adds the credential to `call` (signs it, for the signing kinds).
    pub(super) async fn apply(&self, call: &mut Call, vars: &Vars, fresh: bool) -> Result<()> {
        match self.spec {
            AuthSpec::None => {}
            AuthSpec::Bearer { token } => call.headers.push(("Authorization".into(), format!("Bearer {}", vars.render(token)?))),
            AuthSpec::Basic { user, password } => {
                let pair = format!("{}:{}", vars.render(user)?, vars.render(password)?);
                call.headers.push(("Authorization".into(), format!("Basic {}", b64(pair.as_bytes()))));
            }
            AuthSpec::Header { name, value } => call.headers.push((name.clone(), vars.render(value)?)),
            AuthSpec::Query { name, value } => call.query.push((name.clone(), vars.render(value)?)),
            AuthSpec::Edgegrid { client_token, client_secret, access_token } => {
                let header = edgegrid(
                    call,
                    &vars.render(client_token)?,
                    &vars.render(client_secret)?,
                    &vars.render(access_token)?,
                    chrono::Utc::now(),
                    &sha_hex(format!("{:?}", Instant::now()).as_bytes())[..32],
                )?;
                call.headers.push(("Authorization".into(), header));
            }
            AuthSpec::BinanceWeb3 { api_key, secret_key } => {
                binance_web3(call, &vars.render(api_key)?, &vars.render(secret_key)?, chrono::Utc::now())?;
            }
            AuthSpec::Sigv4 { access_key, secret_key, region, service } => {
                sigv4(
                    call,
                    &vars.render(access_key)?,
                    &vars.render(secret_key)?,
                    &vars.render(region)?,
                    &vars.render(service)?,
                    vars.get("session_token").filter(|t| !t.is_empty()).as_deref(),
                    chrono::Utc::now(),
                )?;
            }
            _ => {
                if let Some((name, value)) = self.granted(vars, fresh).await?.and_then(|g| g.header) {
                    call.headers.push((name, value));
                }
            }
        }
        Ok(())
    }

    async fn granted(&self, vars: &Vars, fresh: bool) -> Result<Option<Granted>> {
        if !self.renews() {
            return Ok(None);
        }
        let mut kept = self.kept.lock().await;
        if !fresh {
            if let Some(g) = kept.as_ref().filter(|g| g.until.is_none_or(|u| u > Instant::now())) {
                return Ok(Some(g.clone()));
            }
        }
        let granted = self.login(vars).await?;
        *kept = Some(granted.clone());
        Ok(Some(granted))
    }

    async fn post_token(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let response = request.send().await.map_err(|e| self.error(format!("login: {}", e.without_url())))?;
        let status = response.status();
        let body = response.text().await.map_err(|e| self.error(e))?;
        if !status.is_success() {
            return Err(self.error(format!("login ({}) {}", status.as_u16(), crate::api::http::error_message(&body))));
        }
        serde_json::from_str(&body).map_err(|_| self.error("login: the answer is not JSON"))
    }

    fn token_of(&self, answer: &Value, pointer: &str, header: &Option<String>, vars: &Vars) -> Result<Granted> {
        let token = answer
            .pointer(pointer)
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
            .filter(|t| !t.is_empty())
            .ok_or_else(|| self.error(format!("login: no token at {pointer}")))?;
        let template = header.clone().unwrap_or_else(|| "Bearer ${token}".to_string());
        let value = vars.with("token", &token).render(&template)?;
        let seconds = answer.get("expires_in").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        Ok(Granted {
            header: Some(("Authorization".into(), value)),
            base: None,
            until: Some(Instant::now() + Duration::from_secs(seconds.unwrap_or(3600).saturating_sub(60).max(30))),
        })
    }

    async fn login(&self, vars: &Vars) -> Result<Granted> {
        match self.spec {
            AuthSpec::OauthClientCredentials { token_url, client_id, client_secret, scope, basic, json, get, extra, header } => {
                let (id, secret) = (vars.render(client_id)?, vars.render(client_secret)?);
                let mut fields: Vec<(String, String)> = vec![("grant_type".into(), "client_credentials".into())];
                if !basic {
                    fields.push(("client_id".into(), id.clone()));
                    fields.push(("client_secret".into(), secret.clone()));
                }
                if let Some(s) = scope {
                    fields.push(("scope".into(), vars.render(s)?));
                }
                for (k, v) in extra {
                    fields.push((k.clone(), vars.render(v)?));
                }
                let url = super::redirected(&vars.render(token_url)?, &self.redirect);
                let mut request = if *get {
                    self.http.get(&url).query(&fields)
                } else if *json {
                    let map: serde_json::Map<String, Value> = fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
                    self.http.post(&url).json(&Value::Object(map))
                } else {
                    self.http.post(&url).form(&fields)
                };
                if *basic {
                    request = request.basic_auth(id, Some(secret));
                }
                let answer = self.post_token(request).await?;
                self.token_of(&answer, "/access_token", header, vars)
            }
            AuthSpec::OauthRefresh { token_url, client_id, client_secret, refresh_token, basic, extra, header } => {
                let (id, secret) = (vars.render(client_id)?, vars.render(client_secret)?);
                let configured = vars.render(refresh_token)?;
                let rotated = std::fs::read_to_string(&self.rotated)
                    .ok()
                    .and_then(|text| text.split_once('\n').map(|(a, b)| (a.to_string(), b.trim().to_string())))
                    .filter(|(origin, _)| *origin == sha_hex(configured.as_bytes()))
                    .map(|(_, token)| token);
                let current = rotated.unwrap_or_else(|| configured.clone());
                let mut fields: Vec<(String, String)> =
                    vec![("grant_type".into(), "refresh_token".into()), ("refresh_token".into(), current.clone())];
                if !basic {
                    fields.push(("client_id".into(), id.clone()));
                    fields.push(("client_secret".into(), secret.clone()));
                }
                for (k, v) in extra {
                    fields.push((k.clone(), vars.render(v)?));
                }
                let mut request = self.http.post(super::redirected(&vars.render(token_url)?, &self.redirect)).form(&fields);
                if *basic {
                    request = request.basic_auth(id, Some(secret));
                }
                let answer = self.post_token(request).await?;
                if let Some(next) = answer.get("refresh_token").and_then(Value::as_str).filter(|t| !t.is_empty() && *t != current) {
                    self.keep_rotated(&configured, next);
                }
                self.token_of(&answer, "/access_token", header, vars)
            }
            AuthSpec::GoogleServiceAccount { key, scopes, subject } => {
                let account = crate::api::auth::parse_service_account(&vars.render(key)?, "the service account key")?;
                let now = chrono::Utc::now().timestamp();
                let audience = account.token_uri.clone().unwrap_or_else(|| crate::api::auth::DEFAULT_TOKEN_URI.to_string());
                let mut claims = serde_json::json!({
                    "iss": account.client_email, "scope": scopes.join(" "), "aud": audience, "iat": now, "exp": now + 3600,
                });
                if let Some(s) = subject {
                    let s = vars.render(s)?;
                    if !s.is_empty() {
                        claims["sub"] = Value::String(s);
                    }
                }
                let key = jsonwebtoken::EncodingKey::from_rsa_pem(account.private_key.as_bytes())
                    .map_err(|_| self.error("the service account's private_key is not an RSA PEM key"))?;
                let assertion = jsonwebtoken::encode(&jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256), &claims, &key)
                    .map_err(|e| self.error(e))?;
                let request = self.http.post(super::redirected(&audience, &self.redirect)).form(&[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                    ("assertion", assertion.as_str()),
                ]);
                let answer = self.post_token(request).await?;
                self.token_of(&answer, "/access_token", &None, vars)
            }
            AuthSpec::Session { url, method, form, body, headers, basic_user, basic_password, token, header, value, base, minutes } => {
                let url = super::redirected(&vars.render(url)?, &self.redirect);
                let mut request = if method == "get" { self.http.get(&url) } else { self.http.post(&url) };
                for (k, v) in headers {
                    request = request.header(k.as_str(), vars.render(v)?);
                }
                if let Some(form) = form {
                    let fields: Vec<(String, String)> =
                        form.iter().map(|(k, v)| Ok((k.clone(), vars.render(v)?))).collect::<Result<_>>()?;
                    request = request.form(&fields);
                }
                if let Some(body) = body {
                    request = request.json(&vars.render_value(body)?);
                }
                if let Some(user) = basic_user {
                    let password = basic_password.as_ref().map(|p| vars.render(p)).transpose()?;
                    request = request.basic_auth(vars.render(user)?, password);
                }
                let answer = self.post_token(request).await?;
                let found = answer
                    .pointer(token)
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| self.error(format!("login: no session at {token}")))?;
                let base = base
                    .as_ref()
                    .and_then(|p| answer.pointer(p))
                    .and_then(Value::as_str)
                    .map(|b| b.trim_end_matches('/').to_string());
                Ok(Granted {
                    header: Some((header.clone(), vars.with("token", found).render(value)?)),
                    base,
                    until: Some(Instant::now() + Duration::from_secs(60 * minutes.unwrap_or(25))),
                })
            }
            _ => Ok(Granted { header: None, base: None, until: None }),
        }
    }

    fn keep_rotated(&self, configured: &str, next: &str) {
        if let Some(dir) = self.rotated.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = format!("{}\n{next}\n", sha_hex(configured.as_bytes()));
        let temp = self.rotated.with_extension("part");
        let written = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
                std::io::Write::write_all(&mut f, text.as_bytes())?;
            }
            #[cfg(not(unix))]
            std::fs::write(&temp, text.as_bytes())?;
            std::fs::rename(&temp, &self.rotated)
        })();
        if let Err(e) = written {
            log::warn!("{}: the new refresh token could not be kept: {e}", self.label);
        }
    }
}

/// The path and query of a call, as sent.
fn target(call: &Call) -> Result<url::Url> {
    let mut url = url::Url::parse(&call.url).map_err(|e| DriverError::Config(format!("{}: {e}", call.url)))?;
    if !call.query.is_empty() {
        url.query_pairs_mut().extend_pairs(call.query.iter());
    }
    Ok(url)
}

/// Akamai's `EG1-HMAC-SHA256` Authorization header.
/// Signs `call` as Binance Web3 asks: the query is put in the URL exactly as
/// signed (RFC 3986), and the signature is Base64 HMAC-SHA256 of timestamp,
/// method, path with query, and body.
pub(super) fn binance_web3(call: &mut Call, api_key: &str, secret_key: &str, at: chrono::DateTime<chrono::Utc>) -> Result<()> {
    if !call.query.is_empty() {
        let query: Vec<String> = call.query.iter().map(|(k, v)| format!("{}={}", aws_encode(k), aws_encode(v))).collect();
        let joiner = if call.url.contains('?') { '&' } else { '?' };
        call.url = format!("{}{joiner}{}", call.url, query.join("&"));
        call.query.clear();
    }
    let url = url::Url::parse(&call.url).map_err(|e| DriverError::Config(format!("{}: {e}", call.url)))?;
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    let timestamp = at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let body = call.body.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
    let mut m = HmacSha256::new_from_slice(secret_key.as_bytes()).expect("HMAC takes any key");
    m.update(format!("{timestamp}{}{path}{body}", call.method.to_ascii_uppercase()).as_bytes());
    let sign = b64(&m.finalize().into_bytes());
    call.headers.push(("X-OC-APIKEY".into(), api_key.to_string()));
    call.headers.push(("X-OC-TIMESTAMP".into(), timestamp));
    call.headers.push(("X-OC-SIGN".into(), sign));
    Ok(())
}

pub(super) fn edgegrid(
    call: &Call,
    client_token: &str,
    client_secret: &str,
    access_token: &str,
    at: chrono::DateTime<chrono::Utc>,
    nonce: &str,
) -> Result<String> {
    let url = target(call)?;
    let timestamp = at.format("%Y%m%dT%H:%M:%S+0000").to_string();
    let prefix = format!("EG1-HMAC-SHA256 client_token={client_token};access_token={access_token};timestamp={timestamp};nonce={nonce};");
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    let content_hash = match (&call.body, call.method.as_str()) {
        (Some(body), "post") => b64(&Sha256::digest(&body[..body.len().min(131072)])),
        _ => String::new(),
    };
    let data = [
        call.method.to_ascii_uppercase(),
        url.scheme().to_string(),
        url.host_str().unwrap_or_default().to_string(),
        path,
        String::new(),
        content_hash,
        prefix.clone(),
    ]
    .join("\t");
    let signing_key = b64(&hmac(client_secret.as_bytes(), timestamp.as_bytes()));
    let signature = b64(&hmac(signing_key.as_bytes(), data.as_bytes()));
    Ok(format!("{prefix}signature={signature}"))
}

/// Signs `call` with AWS Signature Version 4 (headers `X-Amz-Date`,
/// `Authorization`, and `X-Amz-Security-Token` with a session token).
pub(super) fn sigv4(
    call: &mut Call,
    access_key: &str,
    secret_key: &str,
    region: &str,
    service: &str,
    session_token: Option<&str>,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let url = target(call)?;
    let amz_date = at.format("%Y%m%dT%H%M%SZ").to_string();
    let date = &amz_date[..8];
    call.headers.push(("X-Amz-Date".into(), amz_date.clone()));
    if let Some(t) = session_token {
        call.headers.push(("X-Amz-Security-Token".into(), t.to_string()));
    }
    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    let mut headers: Vec<(String, String)> = call
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .filter(|(k, _)| k == "content-type" || k.starts_with("x-amz-"))
        .collect();
    headers.push(("host".into(), host));
    headers.sort();
    let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    let signed = signed.join(";");
    let mut pairs: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (aws_encode(&k), aws_encode(&v))).collect();
    pairs.sort();
    let query: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let path = if url.path().is_empty() { "/" } else { url.path() };
    let payload = sha_hex(call.body.as_deref().unwrap_or_default());
    let canonical = format!(
        "{}\n{path}\n{}\n{canonical_headers}\n{signed}\n{payload}",
        call.method.to_ascii_uppercase(),
        query.join("&")
    );
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha_hex(canonical.as_bytes()));
    let key = [region, service, "aws4_request"]
        .iter()
        .fold(hmac(format!("AWS4{secret_key}").as_bytes(), date.as_bytes()), |k, part| hmac(&k, part.as_bytes()));
    let signature: String = hmac(&key, to_sign.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    call.headers.push((
        "Authorization".into(),
        format!("AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed}, Signature={signature}"),
    ));
    Ok(())
}
