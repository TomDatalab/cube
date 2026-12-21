//! A pipeline as XML (`urn:cube:pipeline:1`) and back, without loss: the
//! configs of the components become nested `<property>` elements, lists
//! `type="list"` with `<item>`s, and scalars carry their JSON type.

use serde_json::{Map, Number, Value};

use super::definition::{Definition, Edge, Mode, Node, Parameter, Position};
use super::formats::escape_xml;

pub const NAMESPACE: &str = "urn:cube:pipeline:1";

/// What an exported pipeline carries besides its definition.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub version: Option<i64>,
    /// The schedule, as the API takes it (`kind`, `everyMinutes`...).
    pub schedule: Option<Value>,
    /// `component` for a custom component; `None`: a pipeline.
    pub kind: Option<String>,
}

fn attr(name: &str, value: &str) -> String {
    format!(" {name}=\"{}\"", escape_xml(value))
}

fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

fn write_value(out: &mut String, tag: &str, name: Option<&str>, value: &Value, indent: usize) {
    let pad = "  ".repeat(indent);
    let name_attr = name.map(|n| attr("name", n)).unwrap_or_default();
    match value {
        Value::Null => out.push_str(&format!("{pad}<{tag}{name_attr} type=\"null\"/>\n")),
        Value::Bool(b) => out.push_str(&format!("{pad}<{tag}{name_attr} type=\"boolean\">{b}</{tag}>\n")),
        Value::Number(n) => out.push_str(&format!("{pad}<{tag}{name_attr} type=\"number\">{n}</{tag}>\n")),
        Value::String(s) => out.push_str(&format!("{pad}<{tag}{name_attr}>{}</{tag}>\n", escape_xml(s))),
        Value::Array(items) => {
            out.push_str(&format!("{pad}<{tag}{name_attr} type=\"list\">\n"));
            for item in items {
                write_value(out, "item", None, item, indent + 1);
            }
            out.push_str(&format!("{pad}</{tag}>\n"));
        }
        Value::Object(map) => {
            out.push_str(&format!("{pad}<{tag}{name_attr} type=\"object\">\n"));
            for (k, v) in map {
                write_value(out, "property", Some(k), v, indent + 1);
            }
            out.push_str(&format!("{pad}</{tag}>\n"));
        }
    }
}

fn write_properties(out: &mut String, value: &Value, indent: usize) {
    if let Value::Object(map) = value {
        for (k, v) in map {
            write_value(out, "property", Some(k), v, indent);
        }
    }
}

/// The XML of a pipeline.
pub fn to_xml(header: &Header, d: &Definition) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!("<pipeline xmlns=\"{NAMESPACE}\""));
    if let Some(id) = &header.id {
        out.push_str(&attr("id", id));
    }
    out.push_str(&attr("name", &header.name));
    out.push_str(&attr("mode", d.mode.as_str()));
    if let Some(kind) = header.kind.as_deref().filter(|k| *k != "pipeline") {
        out.push_str(&attr("kind", kind));
    }
    out.push_str(&attr("format", &d.version.to_string()));
    if let Some(v) = header.version {
        out.push_str(&attr("version", &v.to_string()));
    }
    out.push_str(">\n");
    if !header.description.is_empty() {
        out.push_str(&format!("  <description>{}</description>\n", escape_xml(&header.description)));
    }
    out.push_str("  <settings>\n");
    write_properties(&mut out, &serde_json::to_value(&d.settings).unwrap_or_default(), 2);
    out.push_str("  </settings>\n");
    if d.mode == Mode::Streaming {
        out.push_str("  <streaming>\n");
        write_properties(&mut out, &serde_json::to_value(&d.streaming).unwrap_or_default(), 2);
        out.push_str("  </streaming>\n");
    }
    if !d.parameters.is_empty() {
        out.push_str("  <parameters>\n");
        for p in &d.parameters {
            out.push_str(&format!("    <parameter{}{}", attr("name", &p.name), attr("default", &p.default)));
            if let Some(desc) = &p.description {
                out.push_str(&attr("description", desc));
            }
            out.push_str("/>\n");
        }
        out.push_str("  </parameters>\n");
    }
    out.push_str("  <components>\n");
    for n in &d.nodes {
        out.push_str(&format!(
            "    <component{}{}{}{}{}{}>\n",
            attr("id", &n.id),
            attr("type", &n.kind),
            attr("name", &n.name),
            attr("x", &number(n.position.x)),
            attr("y", &number(n.position.y)),
            n.parent.as_deref().map(|p| attr("container", p)).unwrap_or_default()
        ));
        write_properties(&mut out, &n.config, 3);
        out.push_str("    </component>\n");
    }
    out.push_str("  </components>\n  <links>\n");
    for e in &d.edges {
        out.push_str(&format!(
            "    <link{}{}{}{}{}/>\n",
            attr("id", &e.id),
            attr("from", &e.from),
            attr("fromPort", &e.from_port),
            attr("to", &e.to),
            attr("toPort", &e.to_port)
        ));
    }
    out.push_str("  </links>\n");
    if let Some(Value::Object(s)) = &header.schedule {
        out.push_str("  <schedule>\n");
        write_properties(&mut out, &Value::Object(s.clone()), 2);
        out.push_str("  </schedule>\n");
    }
    out.push_str("</pipeline>\n");
    out
}

// ---- reading ---------------------------------------------------------------

/// An element read: its name, attributes, children and text.
#[derive(Debug, Default)]
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<El>,
    text: String,
}

impl El {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn child(&self, name: &str) -> Option<&El> {
        self.children.iter().find(|c| c.name == name)
    }
}

const MAX_DEPTH: usize = 64;

fn parse(text: &str) -> Result<El, String> {
    use xmlparser::{ElementEnd, Token, Tokenizer};
    let mut stack: Vec<El> = vec![El::default()];
    for token in Tokenizer::from(text) {
        let token = token.map_err(|e| format!("The XML is not well formed: {e}"))?;
        match token {
            Token::ElementStart { local, .. } => {
                if stack.len() > MAX_DEPTH {
                    return Err("The XML is nested too deep".into());
                }
                stack.push(El { name: local.as_str().to_string(), ..El::default() });
            }
            Token::Attribute { local, value, .. } => {
                if let Some(top) = stack.last_mut() {
                    top.attrs.push((local.as_str().to_string(), unescape(value.as_str())));
                }
            }
            Token::Text { text } => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&unescape(text.as_str()));
                }
            }
            Token::Cdata { text, .. } => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(text.as_str());
                }
            }
            Token::ElementEnd { end, .. } => match end {
                ElementEnd::Open => {}
                ElementEnd::Empty | ElementEnd::Close(..) => {
                    if stack.len() < 2 {
                        return Err("The XML closes an element it did not open".into());
                    }
                    let done = stack.pop().unwrap_or_default();
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(done);
                    }
                }
            },
            _ => {}
        }
    }
    let mut root = stack.pop().ok_or("Empty XML")?;
    if !stack.is_empty() {
        return Err("The XML ends inside an element".into());
    }
    root.children.pop().ok_or_else(|| "The XML has no element".to_string())
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn read_value(el: &El) -> Result<Value, String> {
    Ok(match el.attr("type").unwrap_or(if el.children.is_empty() { "string" } else { "object" }) {
        "null" => Value::Null,
        "boolean" => Value::Bool(el.text.trim() == "true"),
        "number" => {
            let t = el.text.trim();
            if let Ok(i) = t.parse::<i64>() {
                Value::from(i)
            } else {
                let f: f64 = t.parse().map_err(|_| format!("{t} is not a number"))?;
                Number::from_f64(f).map(Value::Number).ok_or_else(|| format!("{t} is not a number"))?
            }
        }
        "list" => Value::Array(el.children.iter().filter(|c| c.name == "item").map(read_value).collect::<Result<_, _>>()?),
        "object" => Value::Object(read_properties(el)?),
        _ => Value::String(el.text.clone()),
    })
}

fn read_properties(el: &El) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();
    for p in el.children.iter().filter(|c| c.name == "property") {
        let name = p.attr("name").ok_or("A <property> has no name")?;
        map.insert(name.to_string(), read_value(p)?);
    }
    Ok(map)
}

/// A `<schedule>`: nested properties, or attributes (`kind="weekly"
/// at="08:00" days="1,3" enabled="true"`).
fn schedule_of(el: &El) -> Result<Value, String> {
    let mut map = read_properties(el)?;
    for (k, v) in &el.attrs {
        if k == "xmlns" {
            continue;
        }
        let value = match k.as_str() {
            "days" => Value::Array(v.split(',').filter_map(|d| d.trim().parse::<u64>().ok()).map(Value::from).collect()),
            "enabled" => Value::Bool(v == "true"),
            "everyMinutes" => v.parse::<u64>().map(Value::from).unwrap_or(Value::Null),
            _ => Value::String(v.clone()),
        };
        map.entry(k.clone()).or_insert(value);
    }
    Ok(Value::Object(map))
}

/// A pipeline from its XML: the header and the definition (not validated).
pub fn from_xml(text: &str) -> Result<(Header, Definition), String> {
    let root = parse(text)?;
    if root.name != "pipeline" {
        return Err(format!("The XML is a <{}>, not a <pipeline>", root.name));
    }
    let mode = match root.attr("mode").unwrap_or("batch") {
        m => Mode::parse(m).ok_or_else(|| format!("Unknown mode {m}"))?,
    };
    let format = root.attr("format").map(|f| f.parse::<u32>().map_err(|_| format!("Unknown format {f}"))).transpose()?.unwrap_or(super::definition::VERSION);
    let mut d = Definition { version: format, mode, ..Definition::default() };
    if let Some(s) = root.child("settings") {
        d.settings = serde_json::from_value(Value::Object(read_properties(s)?)).map_err(|e| format!("<settings>: {e}"))?;
    }
    if let Some(s) = root.child("streaming") {
        d.streaming = serde_json::from_value(Value::Object(read_properties(s)?)).map_err(|e| format!("<streaming>: {e}"))?;
    }
    if let Some(ps) = root.child("parameters") {
        for p in ps.children.iter().filter(|c| c.name == "parameter") {
            d.parameters.push(Parameter {
                name: p.attr("name").unwrap_or("").to_string(),
                default: p.attr("default").unwrap_or("").to_string(),
                description: p.attr("description").map(str::to_string),
            });
        }
    }
    let coordinate = |v: Option<&str>| v.and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    if let Some(cs) = root.child("components") {
        for c in cs.children.iter().filter(|c| c.name == "component") {
            d.nodes.push(Node {
                id: c.attr("id").ok_or("A <component> has no id")?.to_string(),
                kind: c.attr("type").ok_or("A <component> has no type")?.to_string(),
                name: c.attr("name").unwrap_or("").to_string(),
                position: Position { x: coordinate(c.attr("x")), y: coordinate(c.attr("y")) },
                config: Value::Object(read_properties(c)?),
                parent: c.attr("container").map(str::to_string),
            });
        }
    }
    if let Some(ls) = root.child("links") {
        for (i, l) in ls.children.iter().filter(|c| c.name == "link").enumerate() {
            d.edges.push(Edge {
                id: l.attr("id").map(str::to_string).unwrap_or_else(|| format!("e{}", i + 1)),
                from: l.attr("from").ok_or("A <link> has no from")?.to_string(),
                from_port: l.attr("fromPort").unwrap_or("out").to_string(),
                to: l.attr("to").ok_or("A <link> has no to")?.to_string(),
                to_port: l.attr("toPort").unwrap_or("in").to_string(),
            });
        }
    }
    let header = Header {
        id: root.attr("id").map(str::to_string),
        name: root.attr("name").unwrap_or("").to_string(),
        description: root.child("description").map(|d| d.text.trim().to_string()).unwrap_or_default(),
        version: root.attr("version").and_then(|v| v.parse().ok()),
        schedule: root.child("schedule").map(schedule_of).transpose()?,
        kind: root.attr("kind").map(str::to_string),
    };
    Ok((header, d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pipeline_round_trips_through_xml() {
        let d: Definition = serde_json::from_value(json!({
            "mode": "streaming",
            "nodes": [
                { "id": "a", "type": "stream.generator", "name": "Sensors <A&B>", "position": { "x": 10.5, "y": 20 },
                  "config": { "eventsPerSecond": 100, "columns": [{ "name": "v", "kind": "random_float", "min": 0, "max": 1.5 }], "tls": false, "note": null } },
                { "id": "b", "type": "sink.storage", "config": { "folder": "public/out", "format": "parquet", "options": { "delimiter": "|" } } }
            ],
            "edges": [{ "id": "e1", "from": "a", "to": "b" }],
            "parameters": [{ "name": "day", "default": "2026-01-01" }],
            "streaming": { "windowSeconds": 5 }
        }))
        .unwrap();
        let header = Header {
            id: Some("0193".into()),
            name: "Sensors".into(),
            description: "IoT \"feed\"".into(),
            version: Some(3),
            schedule: Some(json!({ "kind": "daily", "at": "02:00", "enabled": true })),
            kind: Some("component".into()),
        };
        let xml = to_xml(&header, &d);
        assert!(xml.contains("<pipeline xmlns=\"urn:cube:pipeline:1\" id=\"0193\" name=\"Sensors\" mode=\"streaming\""), "{xml}");
        assert!(xml.contains("name=\"Sensors &lt;A&amp;B&gt;\""), "{xml}");
        let (h, back) = from_xml(&xml).unwrap();
        assert_eq!(h, header);
        assert_eq!(back, d);
    }

    #[test]
    fn a_schedule_in_attributes_is_read() {
        let (h, _) = from_xml(r#"<pipeline xmlns="urn:cube:pipeline:1" name="x"><schedule kind="weekly" at="08:00" days="1,3" enabled="true"/></pipeline>"#).unwrap();
        assert_eq!(h.schedule.unwrap(), serde_json::json!({ "kind": "weekly", "at": "08:00", "days": [1, 3], "enabled": true }));
    }

    #[test]
    fn broken_or_foreign_xml_is_refused() {
        assert!(from_xml("<pipeline><components>").is_err());
        assert_eq!(from_xml("<dashboard/>").unwrap_err(), "The XML is a <dashboard>, not a <pipeline>");
        assert!(from_xml("not xml").is_err());
    }
}
