//! Accounts: sign up with an e-mailed code, password reset, "keep me signed
//! in", sign-in with Google, Microsoft and GitHub, invitations, and the first
//! organization of a new user. The routes are in `handlers::accounts`.

pub mod codes;
pub mod mailer;
pub mod oauth;

use std::sync::Arc;
use std::time::Duration;

use mailer::{LogMailer, Mailer, SmtpMailer, Tls};
use oauth::Provider;

/// Validity of a "keep me signed in" token (`CUBE_RBAC_REMEMBER_TTL`).
pub const DEFAULT_REMEMBER_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Who may create an account on their own (`CUBE_SIGNUP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signup {
    /// Anyone with an e-mail address (the default).
    Open,
    /// Only an e-mail with a pending invitation.
    Invite,
    /// Nobody: accounts come from an admin.
    Off,
}

#[derive(Debug, Clone)]
pub struct AccountsConfig {
    pub signup: Signup,
    pub remember_ttl: Duration,
    /// `CUBE_TERMS_URL`, `CUBE_PRIVACY_URL`: links under the sign-in card.
    pub terms_url: Option<String>,
    pub privacy_url: Option<String>,
    /// `CUBE_PUBLIC_URL`: where the browser reaches this server, for the
    /// OAuth callbacks and the links of the e-mails. Without it, the
    /// request's own `Host` is used.
    pub public_url: Option<String>,
    pub providers: Vec<Provider>,
}

impl Default for AccountsConfig {
    fn default() -> Self {
        Self {
            signup: Signup::Open,
            remember_ttl: DEFAULT_REMEMBER_TTL,
            terms_url: None,
            privacy_url: None,
            public_url: None,
            providers: Vec::new(),
        }
    }
}

/// The accounts' settings and the way their e-mails leave.
#[derive(Debug, Clone)]
pub struct Accounts {
    pub config: AccountsConfig,
    pub mailer: Arc<dyn Mailer>,
}

impl Default for Accounts {
    fn default() -> Self {
        Self {
            config: AccountsConfig::default(),
            mailer: Arc::new(LogMailer),
        }
    }
}

impl Accounts {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self, String>
    where
        F: Fn(&str) -> Option<String>,
    {
        let var = |name: &str| lookup(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let signup = match var("CUBE_SIGNUP").as_deref() {
            None | Some("open") => Signup::Open,
            Some("invite") => Signup::Invite,
            Some("off") => Signup::Off,
            Some(other) => {
                return Err(format!(
                    "CUBE_SIGNUP={other} is not supported: use open, invite or off"
                ))
            }
        };
        let remember_ttl = match var("CUBE_RBAC_REMEMBER_TTL") {
            Some(v) => super::config::parse_duration(&v)
                .map_err(|e| format!("CUBE_RBAC_REMEMBER_TTL: {e}"))?,
            None => DEFAULT_REMEMBER_TTL,
        };
        let mailer: Arc<dyn Mailer> = match var("CUBE_SMTP_HOST") {
            None => Arc::new(LogMailer),
            Some(host) => {
                let port: u16 = match var("CUBE_SMTP_PORT") {
                    Some(p) => p
                        .parse()
                        .map_err(|_| format!("CUBE_SMTP_PORT: `{p}` is not a port"))?,
                    None => 465,
                };
                let tls = match var("CUBE_SMTP_TLS").as_deref() {
                    Some("implicit") => Tls::Implicit,
                    Some("starttls") => Tls::StartTls,
                    Some("none") => Tls::None,
                    Some(other) => {
                        return Err(format!(
                            "CUBE_SMTP_TLS={other} is not supported: use implicit, starttls or none"
                        ))
                    }
                    None if port == 465 => Tls::Implicit,
                    None => Tls::StartTls,
                };
                let user = var("CUBE_SMTP_USER");
                let from = var("CUBE_SMTP_FROM")
                    .or_else(|| user.clone())
                    .ok_or("CUBE_SMTP_HOST needs CUBE_SMTP_FROM (or CUBE_SMTP_USER)")?;
                Arc::new(SmtpMailer {
                    host,
                    port,
                    user,
                    password: var("CUBE_SMTP_PASSWORD"),
                    from,
                    tls,
                    timeout: Duration::from_secs(30),
                })
            }
        };
        Ok(Self {
            config: AccountsConfig {
                signup,
                remember_ttl,
                terms_url: var("CUBE_TERMS_URL"),
                privacy_url: var("CUBE_PRIVACY_URL"),
                public_url: var("CUBE_PUBLIC_URL").map(|u| u.trim_end_matches('/').to_string()),
                providers: oauth::providers_from(&var)?,
            },
            mailer,
        })
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.config.providers.iter().find(|p| p.id == id)
    }
}

/// An e-mail address as stored and compared: trimmed and lower-case. `None`
/// when it does not look like one.
pub fn normalize_email(email: &str) -> Option<String> {
    let email = email.trim().to_lowercase();
    let (local, domain) = email.split_once('@')?;
    let valid = !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && email.len() <= 254
        && !email.contains(|c: char| c.is_whitespace() || "<>()[],;:\"\\".contains(c))
        && !domain.contains('@');
    valid.then_some(email)
}

/// A username for a new account from its e-mail: the local part, with what a
/// user id cannot hold turned into `-`; never shaped like a UUID.
pub fn username_base(email: &str) -> String {
    let local = email.split('@').next().unwrap_or("");
    let mut out = String::new();
    for c in local.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out = out.trim_matches('-').to_string();
    out.truncate(40);
    let out = out.trim_matches('-').to_string();
    if out.is_empty() || super::store::is_uuid(&out) {
        "user".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_trimmed_lower_case_and_checked() {
        assert_eq!(normalize_email("  Ann@Example.COM ").as_deref(), Some("ann@example.com"));
        for bad in ["", "ann", "ann@", "@example.com", "ann@example", "a b@example.com", "a@b@example.com", "a<b>@example.com"] {
            assert_eq!(normalize_email(bad), None, "{bad}");
        }
    }

    #[test]
    fn usernames_come_from_the_local_part() {
        assert_eq!(username_base("Ann.Lee+cube@example.com"), "ann-lee-cube");
        assert_eq!(username_base("...@example.com"), "user");
        assert_eq!(username_base(&format!("{}@example.com", "x".repeat(80))).len(), 40);
    }

    #[test]
    fn smtp_and_signup_come_from_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        };
        let accounts = Accounts::from_lookup(env(&[])).unwrap();
        assert_eq!(accounts.config.signup, Signup::Open);
        assert!(format!("{:?}", accounts.mailer).contains("LogMailer"));

        let accounts = Accounts::from_lookup(env(&[
            ("CUBE_SMTP_HOST", "mail.example.com"),
            ("CUBE_SMTP_USER", "me@example.com"),
            ("CUBE_SMTP_PASSWORD", "not-a-real-password"),
            ("CUBE_SIGNUP", "invite"),
        ]))
        .unwrap();
        let shown = format!("{:?}", accounts.mailer);
        assert!(shown.contains("mail.example.com") && shown.contains("Implicit"), "{shown}");
        assert!(!shown.contains("not-a-real-password"));
        assert_eq!(accounts.config.signup, Signup::Invite);

        assert!(Accounts::from_lookup(env(&[("CUBE_SIGNUP", "maybe")])).is_err());
    }
}
