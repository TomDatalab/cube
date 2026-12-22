//! Sign-in with Google, Microsoft and GitHub (OAuth 2 authorization code with
//! PKCE). A provider is on when its `CUBE_OAUTH_<ID>_CLIENT_ID` and
//! `_CLIENT_SECRET` are set; it then yields the user's verified e-mail.

use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Google,
    Microsoft,
    GitHub,
}

#[derive(Clone)]
pub struct Provider {
    /// `google`, `microsoft` or `github`: the path segment and the env name.
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub client_id: String,
    pub client_secret: String,
    pub authorize_url: String,
    pub token_url: String,
    /// Google and Microsoft: the OIDC userinfo; GitHub: `/user`.
    pub userinfo_url: String,
    /// GitHub only: `/user/emails`.
    pub emails_url: Option<String>,
    pub scope: &'static str,
    /// Microsoft: the tenant; e-mails of `common`/`organizations` are only
    /// trusted from personal accounts, which Microsoft verifies.
    pub tenant: Option<String>,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("id", &self.id)
            .field("client_id", &self.client_id)
            .field("authorize_url", &self.authorize_url)
            .finish_non_exhaustive()
    }
}

/// The tenant of personal Microsoft accounts.
const MSA_TENANT: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

pub fn providers_from(var: &dyn Fn(&str) -> Option<String>) -> Result<Vec<Provider>, String> {
    let mut out = Vec::new();
    for (id, label, kind) in [
        ("google", "Google", Kind::Google),
        ("microsoft", "Microsoft", Kind::Microsoft),
        ("github", "GitHub", Kind::GitHub),
    ] {
        let up = id.to_ascii_uppercase();
        let client_id = var(&format!("CUBE_OAUTH_{up}_CLIENT_ID"));
        let client_secret = var(&format!("CUBE_OAUTH_{up}_CLIENT_SECRET"));
        let (client_id, client_secret) = match (client_id, client_secret) {
            (Some(i), Some(s)) => (i, s),
            (None, None) => continue,
            _ => {
                return Err(format!(
                    "CUBE_OAUTH_{up}_CLIENT_ID and CUBE_OAUTH_{up}_CLIENT_SECRET go together"
                ))
            }
        };
        out.push(match kind {
            Kind::Google => Provider {
                id,
                label,
                kind,
                client_id,
                client_secret,
                authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                token_url: "https://oauth2.googleapis.com/token".into(),
                userinfo_url: "https://openidconnect.googleapis.com/v1/userinfo".into(),
                emails_url: None,
                scope: "openid email profile",
                tenant: None,
            },
            Kind::Microsoft => {
                let tenant = var("CUBE_OAUTH_MICROSOFT_TENANT").unwrap_or_else(|| "common".into());
                Provider {
                    id,
                    label,
                    kind,
                    client_id,
                    client_secret,
                    authorize_url: format!(
                        "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"
                    ),
                    token_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
                    userinfo_url: "https://graph.microsoft.com/oidc/userinfo".into(),
                    emails_url: None,
                    scope: "openid email profile",
                    tenant: Some(tenant),
                }
            }
            Kind::GitHub => Provider {
                id,
                label,
                kind,
                client_id,
                client_secret,
                authorize_url: "https://github.com/login/oauth/authorize".into(),
                token_url: "https://github.com/login/oauth/access_token".into(),
                userinfo_url: "https://api.github.com/user".into(),
                emails_url: Some("https://api.github.com/user/emails".into()),
                scope: "read:user user:email",
                tenant: None,
            },
        });
    }
    Ok(out)
}

/// The PKCE S256 challenge of `verifier`.
pub fn challenge(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Provider {
    /// Where the browser goes to sign in.
    pub fn authorize(&self, redirect_uri: &str, state: &str, verifier: &str) -> String {
        let mut url = format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}\
             &code_challenge={}&code_challenge_method=S256",
            self.authorize_url,
            encode(&self.client_id),
            encode(redirect_uri),
            encode(self.scope),
            encode(state),
            encode(&challenge(verifier)),
        );
        if self.kind == Kind::Google || self.kind == Kind::Microsoft {
            url.push_str("&prompt=select_account");
        }
        url
    }

    /// Trades the code for the user's verified e-mail and name.
    pub async fn identity(
        &self,
        http: &reqwest::Client,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<Identity, String> {
        let token: Value = http
            .post(&self.token_url)
            .header("Accept", "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("code_verifier", verifier),
            ])
            .send()
            .await
            .map_err(|e| format!("{} did not answer: {e}", self.label))?
            .json()
            .await
            .map_err(|e| format!("{} answered something unexpected: {e}", self.label))?;
        let access = token["access_token"].as_str().ok_or_else(|| {
            let why = token["error_description"]
                .as_str()
                .or(token["error"].as_str())
                .unwrap_or("no access token");
            format!("{} refused the sign-in: {why}", self.label)
        })?;
        let get = |url: &str| {
            http.get(url)
                .bearer_auth(access)
                .header("Accept", "application/json")
                .header("User-Agent", "cube")
        };
        let info: Value = get(&self.userinfo_url)
            .send()
            .await
            .map_err(|e| format!("{} did not answer: {e}", self.label))?
            .json()
            .await
            .map_err(|e| format!("{} answered something unexpected: {e}", self.label))?;
        let email = match self.kind {
            Kind::Google => match (info["email"].as_str(), info["email_verified"].as_bool()) {
                (Some(e), Some(true)) => e.to_string(),
                _ => return Err("Google has no verified e-mail for this account".into()),
            },
            Kind::Microsoft => {
                let tenant = self.tenant.as_deref().unwrap_or("common");
                let multi = matches!(tenant, "common" | "organizations");
                let tid = token["id_token"].as_str().and_then(id_token_claim_tid);
                if multi && tid.as_deref() != Some(MSA_TENANT) {
                    return Err(
                        "Microsoft work accounts need CUBE_OAUTH_MICROSOFT_TENANT set to your tenant"
                            .into(),
                    );
                }
                info["email"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or("Microsoft has no e-mail for this account")?
            }
            Kind::GitHub => {
                let url = self.emails_url.as_deref().unwrap_or_default();
                let emails: Value = get(url)
                    .send()
                    .await
                    .map_err(|e| format!("GitHub did not answer: {e}"))?
                    .json()
                    .await
                    .map_err(|e| format!("GitHub answered something unexpected: {e}"))?;
                emails
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| e["primary"] == true && e["verified"] == true)
                    .and_then(|e| e["email"].as_str())
                    .map(str::to_string)
                    .ok_or("GitHub has no verified primary e-mail for this account")?
            }
        };
        let name = info["name"]
            .as_str()
            .or(info["login"].as_str())
            .map(str::to_string);
        Ok(Identity { email, name })
    }
}

/// The `tid` claim of an ID token, read without checking its signature: it
/// came straight from the provider's token endpoint over TLS.
fn id_token_claim_tid(token: &str) -> Option<String> {
    use base64::Engine;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims["tid"].as_str().map(str::to_string)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub email: String,
    pub name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_needs_both_its_id_and_its_secret() {
        let none = providers_from(&|_| None).unwrap();
        assert!(none.is_empty());
        let one = providers_from(&|n: &str| match n {
            "CUBE_OAUTH_GITHUB_CLIENT_ID" => Some("id".into()),
            "CUBE_OAUTH_GITHUB_CLIENT_SECRET" => Some("not-a-real-secret".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, "github");
        assert!(!format!("{:?}", one[0]).contains("not-a-real-secret"));
        assert!(providers_from(&|n: &str| (n == "CUBE_OAUTH_GOOGLE_CLIENT_ID").then(|| "id".into())).is_err());
    }

    #[test]
    fn the_authorize_url_carries_state_and_pkce() {
        let p = &providers_from(&|n: &str| match n {
            "CUBE_OAUTH_GOOGLE_CLIENT_ID" => Some("client id".into()),
            "CUBE_OAUTH_GOOGLE_CLIENT_SECRET" => Some("s".into()),
            _ => None,
        })
        .unwrap()[0];
        let url = p.authorize("https://cube.example/cube/v1/auth/oauth/google/callback", "st", "ver");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?response_type=code"));
        assert!(url.contains("client_id=client%20id"));
        assert!(url.contains("redirect_uri=https%3A%2F%2Fcube.example%2Fcube%2Fv1%2Fauth%2Foauth%2Fgoogle%2Fcallback"));
        assert!(url.contains("state=st"));
        assert!(url.contains(&format!("code_challenge={}", challenge("ver"))));
        // RFC 7636 appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn reads_the_tenant_of_an_id_token() {
        use base64::Engine;
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!(r#"{{"tid":"{MSA_TENANT}"}}"#));
        assert_eq!(id_token_claim_tid(&format!("h.{claims}.s")).as_deref(), Some(MSA_TENANT));
        assert_eq!(id_token_claim_tid("garbage"), None);
    }
}
