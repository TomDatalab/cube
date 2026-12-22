//! The e-mails of the accounts: sign-up and password-reset codes, and
//! invitations. A small SMTP client (implicit TLS on 465, STARTTLS on 587/25)
//! on tokio-rustls, or the server log when no SMTP server is configured.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// One plain-text e-mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
}

#[async_trait]
pub trait Mailer: Send + Sync + std::fmt::Debug {
    async fn send(&self, mail: Mail) -> Result<(), String>;
}

/// Writes each e-mail to the server log: for a server without SMTP, where
/// whoever reads the log reads the codes. Never for production.
#[derive(Debug, Default)]
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, mail: Mail) -> Result<(), String> {
        tracing::warn!(
            to = %mail.to,
            subject = %mail.subject,
            "No SMTP server (CUBE_SMTP_HOST): the e-mail is only logged:\n{}",
            mail.text
        );
        Ok(())
    }
}

/// Keeps the e-mails it is given, for tests.
#[derive(Debug, Default)]
pub struct CaptureMailer {
    pub sent: std::sync::Mutex<Vec<Mail>>,
}

impl CaptureMailer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The e-mails sent to `to`, oldest first.
    pub fn to(&self, to: &str) -> Vec<Mail> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.to.eq_ignore_ascii_case(to))
            .cloned()
            .collect()
    }

    /// The last 6-digit code e-mailed to `to`.
    pub fn last_code(&self, to: &str) -> Option<String> {
        self.to(to).iter().rev().find_map(|m| code_in(&m.text))
    }
}

/// The first run of exactly 6 digits in `text`.
pub fn code_in(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .map(str::to_string)
}

#[async_trait]
impl Mailer for CaptureMailer {
    async fn send(&self, mail: Mail) -> Result<(), String> {
        self.sent.lock().unwrap().push(mail);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    /// TLS from the first byte (port 465).
    Implicit,
    /// Plain, then `STARTTLS` (ports 587 and 25).
    StartTls,
    /// Never encrypted: only for a local test server.
    None,
}

#[derive(Clone)]
pub struct SmtpMailer {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub from: String,
    pub tls: Tls,
    pub timeout: Duration,
}

/// The password stays out of logs.
impl std::fmt::Debug for SmtpMailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpMailer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("from", &self.from)
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

fn tls_connector() -> tokio_rustls::TlsConnector {
    let mut roots = tokio_rustls::rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("ring supports the default TLS versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

async fn tls(host: &str, plain: TcpStream) -> Result<Box<dyn Stream>, String> {
    let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|e| format!("Invalid SMTP host name {host}: {e}"))?;
    let stream = tls_connector()
        .connect(name, plain)
        .await
        .map_err(|e| format!("TLS with {host} failed: {e}"))?;
    Ok(Box::new(stream))
}

/// Reads one reply (all its `NNN-` lines and the last `NNN `): its code and text.
async fn reply<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<(u16, String), String> {
    let mut text = String::new();
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("SMTP read failed: {e}"))?;
        if n == 0 {
            return Err("The SMTP server closed the connection".into());
        }
        let line = line.trim_end();
        if line.len() < 3 {
            return Err(format!("Unexpected SMTP reply: {line}"));
        }
        let code: u16 = line[..3]
            .parse()
            .map_err(|_| format!("Unexpected SMTP reply: {line}"))?;
        text.push_str(line.get(4..).unwrap_or(""));
        text.push('\n');
        if line.as_bytes().get(3) != Some(&b'-') {
            return Ok((code, text));
        }
    }
}

/// Reads one reply and checks its code is one of `ok`: its text.
async fn expect<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    ok: &[u16],
) -> Result<String, String> {
    let (code, text) = reply(reader).await?;
    if ok.contains(&code) {
        Ok(text)
    } else {
        Err(format!("SMTP error {code}: {}", text.trim()))
    }
}

/// Sends `line` and checks the reply.
async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    line: &str,
    ok: &[u16],
) -> Result<String, String> {
    let stream = reader.get_mut();
    stream
        .write_all(format!("{line}\r\n").as_bytes())
        .await
        .map_err(|e| format!("SMTP write failed: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("SMTP write failed: {e}"))?;
    expect(reader, ok).await
}

fn base64(s: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(s)
}

/// A header value: plain ASCII as is, anything else as an RFC 2047 word.
fn header_text(s: &str) -> String {
    if s.is_ascii() && !s.contains(['\r', '\n']) {
        s.to_string()
    } else {
        format!("=?UTF-8?B?{}?=", base64(&s.replace(['\r', '\n'], " ")))
    }
}

/// The message as sent after `DATA`: headers, then the body base64-encoded
/// in 76-character lines (no line can start with a dot), then `.`.
pub fn message(from: &str, mail: &Mail, date: chrono::DateTime<chrono::Utc>, id: &str) -> String {
    let domain = from.rsplit('@').next().unwrap_or("localhost");
    let body = base64(&mail.text);
    let mut lines = String::new();
    for chunk in body.as_bytes().chunks(76) {
        lines.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        lines.push_str("\r\n");
    }
    format!(
        "From: Cube <{from}>\r\nTo: <{to}>\r\nSubject: {subject}\r\nDate: {date}\r\n\
         Message-ID: <{id}@{domain}>\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n\
         {lines}.",
        to = mail.to,
        subject = header_text(&mail.subject),
        date = date.to_rfc2822(),
    )
}

/// An address the SMTP envelope can carry as is.
fn envelope_address(address: &str) -> Result<&str, String> {
    let ok = !address.is_empty()
        && address.contains('@')
        && !address.contains(['<', '>', '\r', '\n', ' ']);
    if ok {
        Ok(address)
    } else {
        Err(format!("Invalid e-mail address: {address}"))
    }
}

impl SmtpMailer {
    async fn deliver(&self, mail: &Mail) -> Result<(), String> {
        let to = envelope_address(&mail.to)?;
        let from = envelope_address(&self.from)?;
        let plain = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| format!("Cannot reach the SMTP server {}:{}: {e}", self.host, self.port))?;
        let stream: Box<dyn Stream> = match self.tls {
            Tls::Implicit => tls(&self.host, plain).await?,
            Tls::None => Box::new(plain),
            Tls::StartTls => {
                let mut r = BufReader::new(plain);
                expect(&mut r, &[220]).await?;
                command(&mut r, "EHLO cube", &[250]).await?;
                command(&mut r, "STARTTLS", &[220]).await?;
                tls(&self.host, r.into_inner()).await?
            }
        };
        let mut s = BufReader::new(stream);
        if self.tls != Tls::StartTls {
            expect(&mut s, &[220]).await?;
        }
        let features = command(&mut s, "EHLO cube", &[250]).await?;
        if let (Some(user), Some(password)) = (&self.user, &self.password) {
            let auth = features
                .lines()
                .find(|l| l.to_ascii_uppercase().starts_with("AUTH"))
                .unwrap_or("")
                .to_ascii_uppercase();
            if auth.contains("PLAIN") || !auth.contains("LOGIN") {
                command(&mut s, 
                    &format!("AUTH PLAIN {}", base64(&format!("\0{user}\0{password}"))),
                    &[235],
                )
                .await
                .map_err(|e| format!("SMTP login failed: {e}"))?;
            } else {
                command(&mut s, "AUTH LOGIN", &[334]).await?;
                command(&mut s, &base64(user), &[334]).await?;
                command(&mut s, &base64(password), &[235])
                    .await
                    .map_err(|e| format!("SMTP login failed: {e}"))?;
            }
        }
        command(&mut s, &format!("MAIL FROM:<{from}>"), &[250]).await?;
        command(&mut s, &format!("RCPT TO:<{to}>"), &[250, 251]).await?;
        command(&mut s, "DATA", &[354]).await?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        command(&mut s, &message(from, mail, chrono::Utc::now(), &id), &[250])
            .await?;
        let _ = command(&mut s, "QUIT", &[221]).await;
        Ok(())
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, mail: Mail) -> Result<(), String> {
        match tokio::time::timeout(self.timeout, self.deliver(&mail)).await {
            Ok(result) => result,
            Err(_) => Err(format!("The SMTP server {} did not answer in time", self.host)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// A plain SMTP server that accepts one message and answers what it got.
    async fn fake_server(auth: &'static str) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut reader = BufReader::new(read);
            let mut seen = Vec::new();
            write.write_all(b"220 fake ESMTP\r\n").await.unwrap();
            let mut in_data = false;
            let mut login_step = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let line = line.trim_end_matches(['\r', '\n']).to_string();
                seen.push(line.clone());
                let answer: &str = if in_data {
                    if line != "." {
                        continue;
                    }
                    in_data = false;
                    "250 queued\r\n"
                } else if login_step == 1 {
                    login_step = 2;
                    "334 password\r\n"
                } else if login_step == 2 {
                    login_step = 0;
                    "235 ok\r\n"
                } else if line.starts_with("EHLO") {
                    if auth == "LOGIN" {
                        "250-fake\r\n250 AUTH LOGIN\r\n"
                    } else {
                        "250-fake\r\n250 AUTH PLAIN LOGIN\r\n"
                    }
                } else if line == "AUTH LOGIN" {
                    login_step = 1;
                    "334 username\r\n"
                } else if line.starts_with("AUTH PLAIN") {
                    "235 ok\r\n"
                } else if line.starts_with("MAIL") || line.starts_with("RCPT") {
                    "250 ok\r\n"
                } else if line == "DATA" {
                    in_data = true;
                    "354 go\r\n"
                } else if line == "QUIT" {
                    write.write_all(b"221 bye\r\n").await.unwrap();
                    break;
                } else {
                    "500 what\r\n"
                };
                write.write_all(answer.as_bytes()).await.unwrap();
            }
            seen
        });
        (port, task)
    }

    fn mailer(port: u16) -> SmtpMailer {
        SmtpMailer {
            host: "127.0.0.1".into(),
            port,
            user: Some("me@example.com".into()),
            password: Some("not-a-real-password".into()),
            from: "me@example.com".into(),
            tls: Tls::None,
            timeout: Duration::from_secs(5),
        }
    }

    fn decoded_body(seen: &[String]) -> String {
        use base64::Engine;
        let start = seen.iter().position(|l| l == "DATA").unwrap();
        let lines = &seen[start + 1..];
        let blank = lines.iter().position(|l| l.is_empty()).unwrap();
        let body: String = lines[blank + 1..]
            .iter()
            .take_while(|l| *l != ".")
            .map(|l| l.as_str())
            .collect();
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(body).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn sends_one_message_with_auth_plain() {
        let (port, server) = fake_server("PLAIN").await;
        let text = "Your code is 123456.\n.\nA line with a dot.";
        mailer(port)
            .send(Mail {
                to: "you@example.com".into(),
                subject: "Your Cube code".into(),
                text: text.into(),
            })
            .await
            .unwrap();
        let seen = server.await.unwrap();
        let plain = format!("AUTH PLAIN {}", base64("\0me@example.com\0not-a-real-password"));
        assert!(seen.contains(&plain), "{seen:?}");
        assert!(seen.contains(&"MAIL FROM:<me@example.com>".to_string()));
        assert!(seen.contains(&"RCPT TO:<you@example.com>".to_string()));
        assert!(seen.contains(&"Subject: Your Cube code".to_string()));
        assert_eq!(decoded_body(&seen), text);
        assert_eq!(seen.last().unwrap(), "QUIT");
    }

    #[tokio::test]
    async fn uses_auth_login_when_the_server_offers_only_that() {
        let (port, server) = fake_server("LOGIN").await;
        mailer(port)
            .send(Mail {
                to: "you@example.com".into(),
                subject: "Olá".into(),
                text: "123456".into(),
            })
            .await
            .unwrap();
        let seen = server.await.unwrap();
        assert!(seen.contains(&"AUTH LOGIN".to_string()), "{seen:?}");
        assert!(seen.contains(&base64("me@example.com")));
        assert!(seen.contains(&base64("not-a-real-password")));
        assert!(seen.contains(&format!("Subject: =?UTF-8?B?{}?=", base64("Olá"))));
    }

    #[tokio::test]
    async fn refuses_an_address_that_would_break_the_envelope() {
        let err = mailer(1)
            .send(Mail {
                to: "you@example.com>\r\nRCPT TO:<other@example.com".into(),
                subject: "x".into(),
                text: "x".into(),
            })
            .await
            .unwrap_err();
        assert!(err.contains("Invalid e-mail address"), "{err}");
    }

    #[test]
    fn finds_the_code_in_a_text() {
        assert_eq!(code_in("Your code: 042917. It expires").as_deref(), Some("042917"));
        assert_eq!(code_in("2026 no code 1234567"), None);
    }
}
