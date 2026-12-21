//! The notifications of a pipeline (`notify.*`): an e-mail (the server's
//! SMTP, an SMTP server of the pipeline's own or SendGrid), an SMS (Twilio),
//! a Microsoft Teams card, a Slack, Discord or Telegram message, or a call
//! of any URL.
//!
//! A notification runs when the nodes it is linked after are done
//! (`when: success`, the default), only when the run fails (`failure`), or
//! in both cases (`always`). Its texts take the run's outcome:
//! `{pipeline} {run} {status} {error} {rowsRead} {rowsWritten} {outputs}
//! {duration} {date} {time}`.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::json;

use super::definition::Node;
use super::engine::{check_url, http_client, Io};

/// What a notification tells: the run as it stands.
#[derive(Debug, Clone)]
pub struct Context {
    pub pipeline: String,
    pub run: String,
    /// `succeeded` or `failed`.
    pub status: String,
    pub error: Option<String>,
    pub rows_read: u64,
    pub rows_written: u64,
    /// What was written: paths, tables and topics.
    pub outputs: Vec<String>,
    pub started: DateTime<Utc>,
}

/// When the notification goes: `success` (default), `failure` or `always`.
pub fn when(node: &Node) -> &str {
    match node.config["when"].as_str() {
        Some("failure") => "failure",
        Some("always") => "always",
        _ => "success",
    }
}

fn cfg<'a>(node: &'a Node, key: &str) -> &'a str {
    node.config[key].as_str().map(str::trim).unwrap_or("")
}

/// `template` with the run's placeholders filled in.
pub fn render(template: &str, ctx: &Context) -> String {
    let now = Utc::now();
    let secs = (now - ctx.started).num_seconds().max(0);
    let duration = if secs >= 3600 {
        format!("{}h {}m", secs / 3600, secs % 3600 / 60)
    } else if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    };
    let outputs = if ctx.outputs.is_empty() { "-".to_string() } else { ctx.outputs.join(", ") };
    template
        .replace("{pipeline}", &ctx.pipeline)
        .replace("{run}", &ctx.run)
        .replace("{status}", &ctx.status)
        .replace("{error}", ctx.error.as_deref().unwrap_or(""))
        .replace("{rowsRead}", &ctx.rows_read.to_string())
        .replace("{rowsWritten}", &ctx.rows_written.to_string())
        .replace("{outputs}", &outputs)
        .replace("{duration}", &duration)
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H:%M:%S UTC").to_string())
}

/// The title and the text of a notification, the defaults when not set.
pub fn texts(node: &Node, ctx: &Context) -> (String, String) {
    let title = match cfg(node, "subject") {
        "" => "Pipeline {pipeline}: {status}".to_string(),
        t => t.to_string(),
    };
    let default_body = if ctx.status == "failed" {
        "The pipeline {pipeline} failed ({date} {time}): {error}\nRun {run}, {rowsRead} rows read, {rowsWritten} written in {duration}."
    } else {
        "The pipeline {pipeline} {status} ({date} {time}).\nRun {run}: {rowsRead} rows read, {rowsWritten} written in {duration}.\nOutputs: {outputs}"
    };
    let body = match cfg(node, "message") {
        "" => default_body.to_string(),
        m => m.to_string(),
    };
    (render(&title, ctx), render(&body, ctx))
}

/// The addresses or numbers of a list written with commas, semicolons or
/// lines.
pub fn recipients(text: &str) -> Vec<String> {
    text.split([',', ';', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

const TIMEOUT: Duration = Duration::from_secs(30);

async fn post(url: &str, private: bool, request: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder) -> Result<(), String> {
    let url = check_url(url, &["https"], private).await?;
    let host = url.host_str().unwrap_or("").to_string();
    let response = request(http_client().post(url)).timeout(TIMEOUT).send().await.map_err(|e| format!("{host}: {e}"))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let text: String = response.text().await.unwrap_or_default().chars().take(300).collect();
    Err(format!("{host} answered {status}: {text}"))
}

/// Sends the notification of `node`; what was sent, for the log.
pub async fn send(node: &Node, ctx: &Context, io: &dyn Io) -> Result<String, String> {
    let (title, text) = texts(node, ctx);
    let private = io.private_network();
    match node.kind.as_str() {
        "notify.email" => {
            let to = recipients(cfg(node, "to"));
            if to.is_empty() {
                return Err("Name who receives it (to)".into());
            }
            match cfg(node, "provider") {
                "" | "server" => {
                    for address in &to {
                        io.send_mail(address, &title, &text).await?;
                    }
                }
                "smtp" => {
                    use crate::rbac::accounts::mailer::{Mail, Mailer, SmtpMailer, Tls};
                    let port: u16 = node.config["port"]
                        .as_u64()
                        .or_else(|| cfg(node, "port").parse().ok())
                        .and_then(|p| u16::try_from(p).ok())
                        .unwrap_or(587);
                    let tls = match cfg(node, "tls") {
                        "implicit" => Tls::Implicit,
                        "none" => Tls::None,
                        "starttls" => Tls::StartTls,
                        _ if port == 465 => Tls::Implicit,
                        _ => Tls::StartTls,
                    };
                    let host = cfg(node, "host");
                    if host.is_empty() {
                        return Err("Name the SMTP server (host)".into());
                    }
                    let user = Some(cfg(node, "user").to_string()).filter(|u| !u.is_empty());
                    let from = match cfg(node, "from") {
                        "" => user.clone().ok_or("Name the sender (from)")?,
                        f => f.to_string(),
                    };
                    let mailer = SmtpMailer {
                        host: host.to_string(),
                        port,
                        user,
                        password: Some(cfg(node, "password").to_string()).filter(|p| !p.is_empty()),
                        from,
                        tls,
                        timeout: TIMEOUT,
                    };
                    for address in &to {
                        mailer.send(Mail { to: address.clone(), subject: title.clone(), text: text.clone() }).await?;
                    }
                }
                "sendgrid" => {
                    let key = cfg(node, "apiKey");
                    let from = cfg(node, "from");
                    if key.is_empty() || from.is_empty() {
                        return Err("SendGrid needs an API key and a sender (from)".into());
                    }
                    let body = json!({
                        "personalizations": [{ "to": to.iter().map(|a| json!({ "email": a })).collect::<Vec<_>>() }],
                        "from": { "email": from },
                        "subject": title,
                        "content": [{ "type": "text/plain", "value": text }],
                    });
                    post("https://api.sendgrid.com/v3/mail/send", private, |r| r.bearer_auth(key).json(&body)).await?;
                }
                other => return Err(format!("Unknown e-mail provider {other}: server, smtp or sendgrid")),
            }
            Ok(format!("e-mail to {}", to.join(", ")))
        }
        "notify.sms" => {
            let sid = cfg(node, "accountSid");
            let token = cfg(node, "authToken");
            let from = cfg(node, "from");
            let to = recipients(cfg(node, "to"));
            if !sid.chars().all(|c| c.is_ascii_alphanumeric()) || sid.is_empty() {
                return Err("The Twilio account SID is letters and digits".into());
            }
            let url = format!("https://api.twilio.com/2010-04-01/Accounts/{sid}/Messages.json");
            let body: String = text.chars().take(1600).collect();
            for number in &to {
                post(&url, private, |r| r.basic_auth(sid, Some(token)).form(&[("To", number.as_str()), ("From", from), ("Body", body.as_str())])).await?;
            }
            Ok(format!("SMS to {}", to.join(", ")))
        }
        "notify.teams" => {
            let url = cfg(node, "webhookUrl");
            let color = if ctx.status == "failed" { "Attention" } else { "Good" };
            let payload = if cfg(node, "format") == "connector" {
                // an Office 365 connector (incoming webhook)
                json!({
                    "@type": "MessageCard",
                    "@context": "https://schema.org/extensions",
                    "summary": title,
                    "themeColor": if ctx.status == "failed" { "D13438" } else { "2EB67D" },
                    "title": title,
                    "text": text.replace('\n', "  \n"),
                })
            } else {
                // a Teams Workflows webhook: an Adaptive Card
                json!({
                    "type": "message",
                    "attachments": [{
                        "contentType": "application/vnd.microsoft.card.adaptive",
                        "content": {
                            "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                            "type": "AdaptiveCard",
                            "version": "1.4",
                            "body": [
                                { "type": "TextBlock", "size": "Medium", "weight": "Bolder", "text": title, "color": color, "wrap": true },
                                { "type": "TextBlock", "text": text, "wrap": true }
                            ]
                        }
                    }]
                })
            };
            post(url, private, |r| r.json(&payload)).await?;
            Ok("Teams message".into())
        }
        "notify.slack" => {
            let payload = json!({ "text": format!("*{title}*\n{text}") });
            post(cfg(node, "webhookUrl"), private, |r| r.json(&payload)).await?;
            Ok("Slack message".into())
        }
        "notify.discord" => {
            let content: String = format!("**{title}**\n{text}").chars().take(2000).collect();
            post(cfg(node, "webhookUrl"), private, |r| r.json(&json!({ "content": content }))).await?;
            Ok("Discord message".into())
        }
        "notify.telegram" => {
            let token = cfg(node, "botToken");
            if !token.chars().all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '_' || c == '-') {
                return Err("The bot token is letters, digits, : _ and -".into());
            }
            let url = format!("https://api.telegram.org/bot{token}/sendMessage");
            let payload = json!({ "chat_id": cfg(node, "chatId"), "text": format!("{title}\n{text}") });
            post(&url, private, |r| r.json(&payload)).await?;
            Ok("Telegram message".into())
        }
        "notify.webhook" => {
            let url = check_url(cfg(node, "url"), &["https", "http"], private).await?;
            let host = url.host_str().unwrap_or("").to_string();
            let method = match cfg(node, "method") {
                "PUT" => reqwest::Method::PUT,
                _ => reqwest::Method::POST,
            };
            let body = match cfg(node, "body") {
                "" => serde_json::to_string(&json!({
                    "pipeline": ctx.pipeline,
                    "run": ctx.run,
                    "status": ctx.status,
                    "error": ctx.error,
                    "rowsRead": ctx.rows_read,
                    "rowsWritten": ctx.rows_written,
                    "outputs": ctx.outputs,
                    "title": title,
                    "message": text,
                }))
                .unwrap_or_default(),
                b => render(b, ctx),
            };
            let mut request = http_client().request(method, url).timeout(TIMEOUT).header("content-type", "application/json").body(body);
            if let Some(headers) = node.config["headers"].as_array() {
                for h in headers {
                    if let (Some(k), Some(v)) = (h["name"].as_str(), h["value"].as_str()) {
                        if !k.trim().is_empty() {
                            request = request.header(k.trim(), v);
                        }
                    }
                }
            }
            let response = request.send().await.map_err(|e| format!("{host}: {e}"))?;
            if !response.status().is_success() {
                let status = response.status();
                let text: String = response.text().await.unwrap_or_default().chars().take(300).collect();
                return Err(format!("{host} answered {status}: {text}"));
            }
            Ok(format!("call of {host}"))
        }
        other => Err(format!("Unknown notification {other}")),
    }
}

/// The values a notification's secret fields hold, to keep out of logs.
pub fn secrets(node: &Node) -> Vec<String> {
    ["password", "apiKey", "authToken", "botToken", "webhookUrl"]
        .iter()
        .filter_map(|k| node.config[*k].as_str())
        .filter(|v| v.len() >= 6)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn ctx(status: &str) -> Context {
        Context {
            pipeline: "DAS daily".into(),
            run: "r1".into(),
            status: status.into(),
            error: (status == "failed").then(|| "Load: timeout".into()),
            rows_read: 10,
            rows_written: 7,
            outputs: vec!["curated/a.parquet".into()],
            started: Utc::now(),
        }
    }

    fn node(kind: &str, config: Value) -> Node {
        serde_json::from_value(json!({ "id": "n", "type": kind, "config": config })).unwrap()
    }

    #[test]
    fn texts_take_the_runs_outcome() {
        let n = node("notify.email", json!({ "subject": "{pipeline} → {status}", "message": "{rowsWritten} rows, {outputs}" }));
        let (title, body) = texts(&n, &ctx("succeeded"));
        assert_eq!(title, "DAS daily → succeeded");
        assert_eq!(body, "7 rows, curated/a.parquet");
        let (title, body) = texts(&node("notify.slack", json!({})), &ctx("failed"));
        assert_eq!(title, "Pipeline DAS daily: failed");
        assert!(body.contains("Load: timeout"), "{body}");
    }

    #[test]
    fn when_and_recipients() {
        assert_eq!(when(&node("notify.email", json!({}))), "success");
        assert_eq!(when(&node("notify.email", json!({ "when": "failure" }))), "failure");
        assert_eq!(recipients("a@x.com; b@y.com,\n c@z.com ,"), ["a@x.com", "b@y.com", "c@z.com"]);
        assert_eq!(secrets(&node("notify.slack", json!({ "webhookUrl": "https://hooks.slack.com/x" }))).len(), 1);
    }
}
