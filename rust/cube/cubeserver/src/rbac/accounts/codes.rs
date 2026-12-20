//! The e-mailed 6-digit codes, the one-time tickets that follow a right code
//! (or an OAuth sign-in), and the OAuth states. Only hashes are stored.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::rbac::store::{Store, StoreError};

/// How long a code stays valid.
pub const CODE_TTL: chrono::Duration = chrono::Duration::minutes(10);
/// Wrong tries before a code is void.
pub const MAX_ATTEMPTS: i32 = 5;
/// Wait before another code goes to the same address.
pub const RESEND_AFTER: chrono::Duration = chrono::Duration::seconds(30);
/// Codes sent to one address in an hour.
pub const MAX_SENDS_PER_HOUR: i64 = 5;
/// How long a ticket stays valid.
pub const TICKET_TTL: chrono::Duration = chrono::Duration::minutes(15);
/// How long an OAuth sign-in may take at the provider.
pub const STATE_TTL: chrono::Duration = chrono::Duration::minutes(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Signup,
    Reset,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Signup => "signup",
            Purpose::Reset => "reset",
        }
    }
}

fn sha256(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    hex(&h.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `n` random bytes, base64url without padding.
pub fn random_token(n: usize) -> String {
    use base64::Engine;
    let mut bytes = vec![0u8; n];
    OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Six uniform random digits.
pub fn random_code() -> String {
    // Rejection sampling keeps every code equally likely.
    loop {
        let n = OsRng.next_u32();
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

fn code_hash(email: &str, purpose: Purpose, code: &str) -> String {
    sha256(&["code", purpose.as_str(), email, code])
}

#[derive(Debug, PartialEq, Eq)]
pub enum Issued {
    Code { code: String, expires_at: DateTime<Utc> },
    /// Asked again too soon: try after this many seconds.
    TooSoon(i64),
    /// Too many codes this hour.
    TooMany,
}

/// A new code for `email` (replacing any earlier one), unless one was sent
/// moments ago or too many this hour.
pub async fn issue_code(store: &Store, email: &str, purpose: Purpose) -> Result<Issued, StoreError> {
    let c = store.conn().await?;
    let now = Utc::now();
    if let Some(row) = c
        .query_opt(
            "SELECT created_at FROM auth_codes WHERE email = $1 AND purpose = $2",
            &[&email, &purpose.as_str()],
        )
        .await?
    {
        let created: DateTime<Utc> = row.get(0);
        let wait = (created + RESEND_AFTER - now).num_seconds();
        if wait > 0 {
            return Ok(Issued::TooSoon(wait));
        }
    }
    drop(c);
    if !allow_send(store, email, purpose.as_str(), MAX_SENDS_PER_HOUR).await? {
        return Ok(Issued::TooMany);
    }
    let c = store.conn().await?;
    let code = random_code();
    let expires_at = now + CODE_TTL;
    c.execute(
        "INSERT INTO auth_codes (email, purpose, code_hash, expires_at, attempts, created_at) \
         VALUES ($1, $2, $3, $4, 0, $5) \
         ON CONFLICT (email, purpose) DO UPDATE SET code_hash = EXCLUDED.code_hash, \
         expires_at = EXCLUDED.expires_at, attempts = 0, created_at = EXCLUDED.created_at",
        &[&email, &purpose.as_str(), &code_hash(email, purpose, &code), &expires_at, &now],
    )
    .await?;
    Ok(Issued::Code { code, expires_at })
}

/// Counts one more e-mail of `kind` to (or by) `key` this hour, unless
/// `max` went out already: then `false`, and nothing is counted. Each kind
/// has its own count, so sign-up mails never use up password resets.
pub async fn allow_send(store: &Store, key: &str, kind: &str, max: i64) -> Result<bool, StoreError> {
    let c = store.conn().await?;
    c.execute(
        "DELETE FROM auth_code_sends WHERE sent_at < now() - interval '1 day'",
        &[],
    )
    .await?;
    let sent: i64 = c
        .query_one(
            "SELECT count(*) FROM auth_code_sends \
             WHERE email = $1 AND purpose = $2 AND sent_at > now() - interval '1 hour'",
            &[&key, &kind],
        )
        .await?
        .get(0);
    if sent >= max {
        return Ok(false);
    }
    c.execute(
        "INSERT INTO auth_code_sends (email, purpose, sent_at) VALUES ($1, $2, now())",
        &[&key, &kind],
    )
    .await?;
    Ok(true)
}

/// What a browser's OAuth cookie is kept as.
pub fn browser_hash(cookie: &str) -> String {
    sha256(&["browser", cookie])
}

#[derive(Debug, PartialEq, Eq)]
pub enum Checked {
    Right,
    /// Wrong; this many tries are left.
    Wrong(i32),
    /// No code, an expired one, or one with no tries left.
    Void,
}

/// Checks `code`. A right code is used up; a wrong one costs a try.
pub async fn check_code(
    store: &Store,
    email: &str,
    purpose: Purpose,
    code: &str,
) -> Result<Checked, StoreError> {
    let c = store.conn().await?;
    let Some(row) = c
        .query_opt(
            "UPDATE auth_codes SET attempts = attempts + 1 \
             WHERE email = $1 AND purpose = $2 AND expires_at > now() AND attempts < $3 \
             RETURNING code_hash, attempts",
            &[&email, &purpose.as_str(), &MAX_ATTEMPTS],
        )
        .await?
    else {
        return Ok(Checked::Void);
    };
    let hash: String = row.get(0);
    let attempts: i32 = row.get(1);
    let code = code.trim().replace(['-', ' '], "");
    if hash == code_hash(email, purpose, &code) {
        c.execute(
            "DELETE FROM auth_codes WHERE email = $1 AND purpose = $2",
            &[&email, &purpose.as_str()],
        )
        .await?;
        Ok(Checked::Right)
    } else if attempts >= MAX_ATTEMPTS {
        Ok(Checked::Void)
    } else {
        Ok(Checked::Wrong(MAX_ATTEMPTS - attempts))
    }
}

#[derive(Debug, Clone)]
pub struct Ticket {
    pub email: Option<String>,
    pub user_id: Option<String>,
    pub remember: bool,
    /// The name the OAuth provider gave, for a new account.
    pub name: Option<String>,
    /// The browser the ticket is for (its OAuth cookie, hashed): only a
    /// request from that browser can use it.
    pub browser: Option<String>,
}

/// A one-time ticket for `purpose` (`signup`, `reset` or `oauth`).
pub async fn issue_ticket(
    store: &Store,
    purpose: &str,
    ticket: &Ticket,
) -> Result<String, StoreError> {
    let token = random_token(32);
    let c = store.conn().await?;
    c.execute(
        "DELETE FROM auth_tickets WHERE expires_at < now()",
        &[],
    )
    .await?;
    c.execute(
        "INSERT INTO auth_tickets (token_hash, purpose, email, user_id, remember, name, expires_at, browser_hash) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &sha256(&["ticket", &token]),
            &purpose,
            &ticket.email,
            &ticket.user_id,
            &ticket.remember,
            &ticket.name,
            &(Utc::now() + TICKET_TTL),
            &ticket.browser,
        ],
    )
    .await?;
    Ok(token)
}

/// The ticket behind `token`, used up; `None` when unknown, used, expired
/// or meant for another browser (`browser`: the hash of the caller's).
pub async fn take_ticket(
    store: &Store,
    purpose: &str,
    token: &str,
    browser: Option<&str>,
) -> Result<Option<Ticket>, StoreError> {
    let c = store.conn().await?;
    Ok(c.query_opt(
        "DELETE FROM auth_tickets WHERE token_hash = $1 AND purpose = $2 AND expires_at > now() \
         AND browser_hash IS NOT DISTINCT FROM $3 \
         RETURNING email, user_id, remember, name, browser_hash",
        &[&sha256(&["ticket", token]), &purpose, &browser],
    )
    .await?
    .map(|r| Ticket {
        email: r.get(0),
        user_id: r.get(1),
        remember: r.get(2),
        name: r.get(3),
        browser: r.get(4),
    }))
}

/// Voids the user's other tickets for `purpose` (after a password reset).
pub async fn drop_tickets(store: &Store, user_id: &str, purpose: &str) -> Result<(), StoreError> {
    let c = store.conn().await?;
    c.execute(
        "DELETE FROM auth_tickets WHERE user_id = $1 AND purpose = $2",
        &[&user_id, &purpose],
    )
    .await?;
    Ok(())
}

/// Remembers an OAuth sign-in on its way to `provider`.
pub async fn save_state(
    store: &Store,
    state: &str,
    provider: &str,
    verifier: &str,
    remember: bool,
    browser: &str,
) -> Result<(), StoreError> {
    let c = store.conn().await?;
    c.execute("DELETE FROM oauth_states WHERE expires_at < now()", &[])
        .await?;
    c.execute(
        "INSERT INTO oauth_states (state_hash, provider, verifier, remember, expires_at, browser_hash) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        &[
            &sha256(&["state", state]),
            &provider,
            &verifier,
            &remember,
            &(Utc::now() + STATE_TTL),
            &browser,
        ],
    )
    .await?;
    Ok(())
}

/// The PKCE verifier and "remember" of a state, used up; `None` unless
/// the browser coming back (`browser`, hashed) is the one that set out.
pub async fn take_state(
    store: &Store,
    state: &str,
    provider: &str,
    browser: &str,
) -> Result<Option<(String, bool)>, StoreError> {
    let c = store.conn().await?;
    Ok(c.query_opt(
        "DELETE FROM oauth_states WHERE state_hash = $1 AND provider = $2 AND expires_at > now() \
         AND browser_hash = $3 RETURNING verifier, remember",
        &[&sha256(&["state", state]), &provider, &browser],
    )
    .await?
    .map(|r| (r.get(0), r.get(1))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_six_digits() {
        for _ in 0..200 {
            let code = random_code();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn a_code_hash_depends_on_the_address_and_the_purpose() {
        let a = code_hash("ann@example.com", Purpose::Signup, "123456");
        assert_ne!(a, code_hash("bob@example.com", Purpose::Signup, "123456"));
        assert_ne!(a, code_hash("ann@example.com", Purpose::Reset, "123456"));
        assert_eq!(a, code_hash("ann@example.com", Purpose::Signup, "123456"));
    }
}
