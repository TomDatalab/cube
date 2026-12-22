//! Google OAuth for the Google connectors.
//!
//! * A service account (GA4): the signed-assertion flow of BigQuery's
//!   [`TokenProvider`], with the connector's own scope.
//! * A user's refresh token (YouTube Analytics): the `refresh_token` grant
//!   of [`RefreshTokenProvider`].
//!
//! Neither the key, the client secret, the refresh token nor an access
//! token ever reaches an error message, a log line or `Debug`.

use async_trait::async_trait;
use base64::Engine;
use serde::Deserialize;
use tokio::sync::Mutex;

pub use crate::bigquery::auth::{unix_time, ServiceAccount, TokenProvider, DEFAULT_TOKEN_URI};
use crate::error::{DriverError, Result};

/// Something that hands out a valid access token.
#[async_trait]
pub trait AccessTokenSource: Send + Sync {
    async fn access_token(&self) -> Result<String>;
}

#[async_trait]
impl AccessTokenSource for TokenProvider {
    async fn access_token(&self) -> Result<String> {
        TokenProvider::access_token(self).await
    }
}

/// A service account from `var`'s value: its JSON, or the JSON in base64.
/// Errors name `var` and never quote the value.
pub fn parse_service_account(value: &str, var: &str) -> Result<ServiceAccount> {
    let value = value.trim();
    let json = if value.starts_with('{') {
        value.to_string()
    } else {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(value.split_whitespace().collect::<String>())
            .map_err(|_| {
                DriverError::Config(format!(
                    "{var} must be the service account's JSON key, or that JSON in base64"
                ))
            })?;
        String::from_utf8(decoded)
            .map_err(|_| DriverError::Config(format!("{var} is base64 of no UTF-8 text")))?
    };
    // serde's message may quote a value of the key: only its place is told.
    let account: ServiceAccount = serde_json::from_str(&json).map_err(|e| {
        let what = match e.classify() {
            serde_json::error::Category::Data => "lacks a field of a service account key \
                 (client_email, private_key) or has one of the wrong type"
                .to_string(),
            _ => format!(
                "is not valid JSON (line {}, column {})",
                e.line(),
                e.column()
            ),
        };
        DriverError::Config(format!("{var} {what}"))
    })?;
    if account.client_email.trim().is_empty() || account.private_key.trim().is_empty() {
        return Err(DriverError::Config(format!(
            "{var} has no client_email or private_key"
        )));
    }
    Ok(account)
}

/// The signed-assertion token of a service account for `scope`; `service`
/// names the API in its errors (`Google Analytics`).
pub fn service_account_token(
    account: ServiceAccount,
    client: reqwest::Client,
    scope: &str,
    service: &'static str,
) -> TokenProvider {
    TokenProvider::with_scopes(account, client, &[scope], service)
}

/// What identifies a service account's credential in a cache identity: its
/// e-mail, key id and a SHA-256 of its key (never the key).
pub fn service_account_fingerprint(account: &ServiceAccount) -> String {
    use sha2::{Digest, Sha256};
    let key: String = Sha256::digest(account.private_key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!(
        "{}\0{}\0{key}",
        account.client_email,
        account.private_key_id.as_deref().unwrap_or("")
    )
}

/// The `/token` response.
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// An access token with the second (since the epoch) it must be renewed at.
struct Cached {
    token: String,
    renew_at: u64,
}

/// The OAuth `refresh_token` grant: POSTs `client_id`, `client_secret` and
/// `refresh_token` to `token_url` and keeps the access token until a minute
/// before it expires.
pub struct RefreshTokenProvider {
    token_url: String,
    client_id: String,
    client_secret: String,
    refresh_token: String,
    client: reqwest::Client,
    /// Who issues the tokens, in errors (`Google`, `LinkedIn`).
    service: &'static str,
    /// The `client_credentials` grant instead (no refresh token).
    client_credentials: bool,
    /// The `scope` the token is asked for (Microsoft's `.default`).
    scope: Option<String>,
    cached: Mutex<Option<Cached>>,
}

impl std::fmt::Debug for RefreshTokenProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshTokenProvider")
            .field("token_url", &self.token_url)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

impl RefreshTokenProvider {
    pub fn new(
        token_url: impl Into<String>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        refresh_token: impl Into<String>,
        client: reqwest::Client,
    ) -> Self {
        Self {
            token_url: token_url.into(),
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            refresh_token: refresh_token.into(),
            client,
            service: "Google",
            client_credentials: false,
            scope: None,
            cached: Mutex::new(None),
        }
    }

    /// The OAuth `client_credentials` grant: POSTs `client_id` and
    /// `client_secret` to `token_url` (Criteo).
    pub fn client_credentials(
        token_url: impl Into<String>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        client: reqwest::Client,
    ) -> Self {
        Self {
            client_credentials: true,
            ..Self::new(token_url, client_id, client_secret, String::new(), client)
        }
    }

    /// Asks for `scope` too (Microsoft identity platform's
    /// `https://graph.microsoft.com/.default`).
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Names `service` (`LinkedIn`) instead of Google in its errors.
    pub fn with_service(mut self, service: &'static str) -> Self {
        self.service = service;
        self
    }

    /// A valid access token, asked for again a minute before it expires.
    pub async fn access_token(&self) -> Result<String> {
        let now = unix_time();
        let mut cached = self.cached.lock().await;
        if let Some(token) = cached.as_ref() {
            if token.renew_at > now {
                return Ok(token.token.clone());
            }
        }
        let mut form: Vec<(&str, &str)> = if self.client_credentials {
            vec![
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("grant_type", "client_credentials"),
            ]
        } else {
            vec![
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("refresh_token", self.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ]
        };
        if let Some(scope) = &self.scope {
            form.push(("scope", scope.as_str()));
        }
        let response = self
            .client
            .post(&self.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|e| DriverError::Connection {
                pool_name: self.service.to_lowercase(),
                // Without the URL's query: reqwest's message names only the URL.
                message: format!(
                    "Unable to request a {} access token: {}",
                    self.service,
                    e.without_url()
                ),
            })?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(DriverError::Config(format!(
                "{} refused the {} ({}): {}",
                self.service,
                if self.client_credentials { "client credentials" } else { "refresh token" },
                status.as_u16(),
                token_error(&body)
            )));
        }
        let token: TokenResponse = serde_json::from_str(&body).map_err(|_| {
            DriverError::Config(format!("Unexpected {} token response", self.service))
        })?;
        let lifetime = token.expires_in.unwrap_or(3600).saturating_sub(60);
        *cached = Some(Cached {
            token: token.access_token.clone(),
            renew_at: now + lifetime,
        });
        Ok(token.access_token)
    }
}

#[async_trait]
impl AccessTokenSource for RefreshTokenProvider {
    async fn access_token(&self) -> Result<String> {
        RefreshTokenProvider::access_token(self).await
    }
}

/// `error` and `error_description` of an OAuth error body (they name what
/// went wrong, never a credential); the trimmed body when it has neither.
fn token_error(body: &str) -> String {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let field = |name: &str| {
        parsed
            .as_ref()
            .and_then(|v| v.get(name))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    match (field("error"), field("error_description")) {
        (Some(e), Some(d)) => format!("{e}: {d}"),
        (Some(e), None) => e,
        (None, Some(d)) => d,
        (None, None) => body.trim().chars().take(300).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aws_test_server::{MockResponse, MockServer};

    fn form(body: &[u8]) -> std::collections::HashMap<String, String> {
        url::form_urlencoded::parse(body).into_owned().collect()
    }

    #[tokio::test]
    async fn refresh_token_grant_is_cached_until_expiry() {
        let server = MockServer::start(|_| {
            MockResponse::json(
                200,
                "application/json",
                serde_json::json!({"access_token": "ya29.one", "expires_in": 3600}),
            )
        })
        .await;
        let provider = RefreshTokenProvider::new(
            format!("{}/token", server.endpoint),
            "client-1",
            "shh-client-secret",
            "1//refresh-secret",
            reqwest::Client::new(),
        );
        assert_eq!(provider.access_token().await.unwrap(), "ya29.one");
        assert_eq!(provider.access_token().await.unwrap(), "ya29.one");
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].target, "/token");
        let fields = form(&requests[0].body);
        assert_eq!(fields["grant_type"], "refresh_token");
        assert_eq!(fields["client_id"], "client-1");
        assert_eq!(fields["client_secret"], "shh-client-secret");
        assert_eq!(fields["refresh_token"], "1//refresh-secret");

        let shown = format!("{provider:?}");
        assert!(shown.contains("client-1"));
        for secret in ["shh-client-secret", "1//refresh-secret", "ya29.one"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[tokio::test]
    async fn a_token_about_to_expire_is_asked_for_again() {
        let server = MockServer::start(|_| {
            MockResponse::json(
                200,
                "application/json",
                serde_json::json!({"access_token": "ya29.short", "expires_in": 30}),
            )
        })
        .await;
        let provider = RefreshTokenProvider::new(
            format!("{}/token", server.endpoint),
            "c",
            "s",
            "r",
            reqwest::Client::new(),
        );
        provider.access_token().await.unwrap();
        provider.access_token().await.unwrap();
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn a_refused_refresh_token_names_the_error_not_the_secrets() {
        let server = MockServer::start(|_| {
            MockResponse::json(
                400,
                "application/json",
                serde_json::json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}),
            )
        })
        .await;
        let provider = RefreshTokenProvider::new(
            format!("{}/token", server.endpoint),
            "c",
            "shh-client-secret",
            "1//refresh-secret",
            reqwest::Client::new(),
        );
        let err = provider.access_token().await.unwrap_err().to_string();
        assert!(
            err.contains("invalid_grant") && err.contains("expired or revoked"),
            "{err}"
        );
        assert!(!err.contains("shh-client-secret") && !err.contains("1//refresh-secret"));
        // The status as a number, as `(401)`/`(403)`/`(400)` patterns expect.
        assert!(err.contains("refused the refresh token (400): invalid_grant"), "{err}");
    }

    #[test]
    fn service_account_errors_never_quote_the_value() {
        let err = parse_service_account("{\"private_key\": 5, \"x\": \"secret-ish\"}", "VAR")
            .unwrap_err()
            .to_string();
        assert!(err.contains("VAR"), "{err}");
        assert!(!err.contains("secret-ish"));
    }
}
