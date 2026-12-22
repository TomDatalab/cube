//! The secrets a pipeline holds (a notification's password, API key, token
//! or webhook URL; the value of an HTTP header) never go back to a client:
//! every answer carries `MASK` in their place, and a definition saved with
//! `MASK` keeps the value it had.

use serde_json::Value;

pub const MASK: &str = "••••••••";

/// The config keys that hold a secret, in a node of `kind`.
fn keys(kind: &str) -> &'static [&'static str] {
    if kind.starts_with("notify.") {
        &["password", "apiKey", "authToken", "botToken", "webhookUrl"]
    } else {
        &[]
    }
}

/// Visits every secret of `node`: its secret keys and its headers' values.
fn each_secret(node: &mut Value, mut f: impl FnMut(&str, &mut Value)) {
    let kind = node["type"].as_str().unwrap_or("").to_string();
    let Some(config) = node.get_mut("config").and_then(Value::as_object_mut) else { return };
    for key in keys(&kind) {
        if let Some(v) = config.get_mut(*key) {
            f(key, v);
        }
    }
    if let Some(headers) = config.get_mut("headers").and_then(Value::as_array_mut) {
        for (i, h) in headers.iter_mut().enumerate() {
            let name = format!("headers.{i}.{}", h["name"].as_str().unwrap_or(""));
            if let Some(v) = h.get_mut("value") {
                f(&name, v);
            }
        }
    }
}

/// `definition` with its secrets masked.
pub fn mask(definition: &Value) -> Value {
    let mut d = definition.clone();
    if let Some(nodes) = d.get_mut("nodes").and_then(Value::as_array_mut) {
        for node in nodes {
            each_secret(node, |_, v| {
                if v.as_str().is_some_and(|s| !s.is_empty()) {
                    *v = Value::String(MASK.into());
                }
            });
        }
    }
    d
}

/// `definition` with each masked secret back to the value it has in `old`
/// (the same node, key and header), or empty when it has none.
pub fn restore(definition: &mut Value, old: &Value) {
    let empty = Vec::new();
    let old_nodes = old["nodes"].as_array().unwrap_or(&empty);
    let Some(nodes) = definition.get_mut("nodes").and_then(Value::as_array_mut) else { return };
    for node in nodes {
        let id = node["id"].as_str().unwrap_or("").to_string();
        let mut before: Vec<(String, Value)> = Vec::new();
        if let Some(o) = old_nodes.iter().find(|n| n["id"].as_str() == Some(id.as_str())) {
            let mut o = o.clone();
            each_secret(&mut o, |k, v| before.push((k.to_string(), v.clone())));
        }
        each_secret(node, |k, v| {
            if v.as_str() == Some(MASK) {
                *v = before.iter().find(|(b, _)| b == k).map(|(_, v)| v.clone()).unwrap_or(Value::String(String::new()));
            }
        });
    }
}

/// The run or pipeline JSON `v` with the secrets of its `definition` masked.
pub fn mask_field(v: &mut Value) {
    if let Some(d) = v.get("definition") {
        if !d.is_null() {
            v["definition"] = mask(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secrets_are_masked_and_kept_on_save() {
        let stored = json!({ "nodes": [
            { "id": "n1", "type": "notify.email", "config": { "provider": "smtp", "host": "mail.x", "password": "hunter22" } },
            { "id": "n2", "type": "source.http", "config": { "headers": [{ "name": "Authorization", "value": "Bearer abc" }] } }
        ]});
        let masked = mask(&stored);
        assert_eq!(masked["nodes"][0]["config"]["password"], MASK);
        assert_eq!(masked["nodes"][0]["config"]["host"], "mail.x");
        assert_eq!(masked["nodes"][1]["config"]["headers"][0]["value"], MASK);
        assert!(!masked.to_string().contains("hunter22"));
        // saved back as it was shown, the secrets stay; a new one replaces
        let mut edited = masked.clone();
        edited["nodes"][0]["config"]["host"] = json!("mail.y");
        restore(&mut edited, &stored);
        assert_eq!(edited["nodes"][0]["config"]["password"], "hunter22");
        assert_eq!(edited["nodes"][1]["config"]["headers"][0]["value"], "Bearer abc");
        let mut changed = masked.clone();
        changed["nodes"][0]["config"]["password"] = json!("new-one");
        restore(&mut changed, &stored);
        assert_eq!(changed["nodes"][0]["config"]["password"], "new-one");
        // a masked value with nothing behind it is emptied, never kept as the mask
        let mut copied = masked;
        copied["nodes"][0]["id"] = json!("other");
        restore(&mut copied, &stored);
        assert_eq!(copied["nodes"][0]["config"]["password"], "");
    }
}
