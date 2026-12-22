//! Custom components: a pipeline saved as a component (`kind = component`)
//! that other pipelines of its workspace drop on their canvas as one node,
//! `custom.<component id>`.
//!
//! Inside a component, `component.input` nodes stand for what flows in
//! (each names its port, `config.port`) and `component.output` nodes for
//! what flows out. Its parameters are the node's fields: `config.params`.
//!
//! Before a pipeline is checked, previewed or run, every custom node is
//! replaced by the component's own nodes ([`expand`]): its parameters
//! applied, its nodes renamed `<node>-<inner node>`, the links into an
//! input port joined to what the input feeds, and what feeds an output
//! joined to the links out of that port. Components may hold components,
//! [`MAX_DEPTH`] levels deep, never themselves.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use uuid::Uuid;

use super::definition::{Definition, Edge, Node};

/// A component's input: a source inside it, a port outside.
pub const INPUT: &str = "component.input";
/// A component's output: a destination inside it, a port outside.
pub const OUTPUT: &str = "component.output";
/// The type of a custom node: `custom.<component id>`.
pub const PREFIX: &str = "custom.";
/// Components inside components, at most.
pub const MAX_DEPTH: usize = 5;
/// Different components one pipeline may use, nested ones included.
pub const MAX_COMPONENTS: usize = 50;

/// The component a custom node's type names.
pub fn component_id(kind: &str) -> Option<Uuid> {
    kind.strip_prefix(PREFIX).and_then(|id| Uuid::parse_str(id).ok())
}

/// The port an input or output node stands for (`in` / `out` by default).
pub fn port_of(node: &Node) -> String {
    let default = if node.kind == INPUT { "in" } else { "out" };
    node.config["port"].as_str().map(str::trim).filter(|p| !p.is_empty()).unwrap_or(default).to_string()
}

/// A component's ports, as its nodes name them, top to bottom on its canvas.
pub fn ports(def: &Definition) -> (Vec<String>, Vec<String>) {
    let collect = |kind: &str| {
        let mut nodes: Vec<&Node> = def.nodes.iter().filter(|n| n.kind == kind).collect();
        nodes.sort_by(|a, b| a.position.y.partial_cmp(&b.position.y).unwrap_or(std::cmp::Ordering::Equal));
        let mut out: Vec<String> = Vec::new();
        for n in nodes {
            let p = port_of(n);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        out
    };
    (collect(INPUT), collect(OUTPUT))
}

/// What a component is to the palette: a source (no input), a destination
/// (no output) or a transformation.
pub fn category(def: &Definition) -> &'static str {
    match ports(def) {
        (i, _) if i.is_empty() => "source",
        (_, o) if o.is_empty() => "destination",
        _ => "transform",
    }
}

/// The problems of a component's own definition, before it is saved.
pub fn check_component(def: &Definition) -> Result<(), String> {
    let (inputs, outputs) = ports(def);
    if inputs.is_empty() && outputs.is_empty() {
        return Err("A component needs an input or an output: add a Component input or a Component output".into());
    }
    for kind in [INPUT, OUTPUT] {
        let mut seen = HashSet::new();
        for n in def.nodes.iter().filter(|n| n.kind == kind) {
            let p = port_of(n);
            if !super::definition::valid_parameter(&p) {
                return Err(format!("The port {p:?} of {}: letters, digits and _ only", super::definition::display(n)));
            }
            if !seen.insert(p.clone()) {
                return Err(format!("Two {} nodes name the port {p}", if kind == INPUT { "input" } else { "output" }));
            }
        }
    }
    Ok(())
}

/// The components a definition uses directly.
pub fn referenced(def: &Definition) -> Vec<Uuid> {
    let mut out = Vec::new();
    for n in &def.nodes {
        if let Some(id) = component_id(&n.kind) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// A component as a pipeline uses it.
#[derive(Debug, Clone)]
pub struct Library {
    pub components: HashMap<Uuid, (String, Definition)>,
}

/// The components `def` uses, nested ones included, from the workspace's
/// custom components (one missing is left out: [`expand`] names it).
pub async fn library(store: &crate::rbac::store::Store, workspace: Uuid, def: &Definition) -> Result<Library, String> {
    let mut components: HashMap<Uuid, (String, Definition)> = HashMap::new();
    let mut asked: HashSet<Uuid> = HashSet::new();
    let mut pending = referenced(def);
    while !pending.is_empty() {
        pending.retain(|id| asked.insert(*id));
        if asked.len() > MAX_COMPONENTS {
            return Err(format!("A pipeline uses at most {MAX_COMPONENTS} different custom components"));
        }
        if pending.is_empty() {
            break;
        }
        let rows = super::store::components(store, workspace, &pending).await.map_err(|e| e.to_string())?;
        pending = Vec::new();
        for (id, name, value) in rows {
            let d: Definition = serde_json::from_value(value).map_err(|e| format!("The component {name} is invalid: {e}"))?;
            pending.extend(referenced(&d));
            components.insert(id, (name, d));
        }
    }
    Ok(Library { components })
}

/// A definition with its custom nodes replaced, and where each of their
/// outputs now comes from (to preview a custom node).
#[derive(Debug, Clone)]
pub struct Expanded {
    pub definition: Definition,
    /// `(custom node, its output port)` → `(inner node, its port)`.
    pub outputs: HashMap<(String, String), (String, String)>,
}

/// `def` with every custom node replaced by the nodes of its component.
pub fn expand(def: &Definition, library: &Library) -> Result<Expanded, String> {
    let mut outputs = HashMap::new();
    let definition = expand_in(def, library, &mut Vec::new(), &mut outputs, true)?;
    Ok(Expanded { definition, outputs })
}

fn expand_in(
    def: &Definition,
    library: &Library,
    stack: &mut Vec<Uuid>,
    aliases: &mut HashMap<(String, String), (String, String)>,
    top: bool,
) -> Result<Definition, String> {
    if !def.nodes.iter().any(|n| n.kind.starts_with(PREFIX)) {
        return Ok(def.clone());
    }
    if stack.len() >= MAX_DEPTH {
        return Err(format!("Components are nested more than {MAX_DEPTH} levels deep"));
    }
    // one custom node at a time, over what the others became: a link of
    // order between two custom nodes reaches both
    let mut cur = def.clone();
    while let Some(node) = cur.nodes.iter().find(|n| n.kind.starts_with(PREFIX)).cloned() {
        cur = expand_one(&cur, &node, library, stack, aliases, top)?;
    }
    Ok(cur)
}

fn expand_one(
    def: &Definition,
    node: &Node,
    library: &Library,
    stack: &mut Vec<Uuid>,
    aliases: &mut HashMap<(String, String), (String, String)>,
    top: bool,
) -> Result<Definition, String> {
    let mut out = def.clone();
    let mut taken: HashSet<String> = def.nodes.iter().map(|n| n.id.clone()).collect();
    {
        let label = super::definition::display(node);
        let id = component_id(&node.kind).ok_or_else(|| format!("{label}: unknown component {}", node.kind))?;
        if stack.contains(&id) {
            return Err(format!("{label}: a component cannot hold itself"));
        }
        let (name, inner) = library
            .components
            .get(&id)
            .ok_or_else(|| format!("{label}: its component was deleted or is not in this workspace"))?;
        // the node's values for the component's parameters
        let mut values = BTreeMap::new();
        if let Some(params) = node.config["params"].as_object() {
            for (k, v) in params {
                if !inner.parameters.iter().any(|p| &p.name == k) {
                    continue;
                }
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                if !text.is_empty() {
                    values.insert(k.clone(), text);
                }
            }
        }
        stack.push(id);
        let inner = expand_in(&inner.with_parameters(&values), library, stack, &mut HashMap::new(), false)?;
        stack.pop();
        let (in_ports, out_ports) = ports(&inner);

        // the component's nodes, renamed under the custom node
        let mut renamed: HashMap<String, String> = HashMap::new();
        for n in inner.nodes.iter().filter(|n| n.kind != INPUT && n.kind != OUTPUT) {
            let mut fresh = format!("{}-{}", node.id, n.id);
            let mut k = 2;
            while taken.contains(&fresh) {
                fresh = format!("{}-{}-{k}", node.id, n.id);
                k += 1;
            }
            taken.insert(fresh.clone());
            renamed.insert(n.id.clone(), fresh.clone());
            let inner_name = super::definition::display(n);
            out.nodes.push(Node {
                id: fresh,
                kind: n.kind.clone(),
                name: format!("{label} › {inner_name}"),
                position: node.position.clone(),
                config: n.config.clone(),
                // inside the component's own containers, else where the custom node sits
                parent: n.parent.clone().or_else(|| node.parent.clone()),
            });
        }
        for n in out.nodes.iter_mut() {
            if let Some(p) = n.parent.clone() {
                if let Some(fresh) = renamed.get(&p) {
                    if n.id.starts_with(&format!("{}-", node.id)) {
                        n.parent = Some(fresh.clone());
                    }
                }
            }
        }
        let edge_id = |out: &Definition| {
            let mut i = out.edges.len();
            loop {
                let id = format!("x{i}");
                if !out.edges.iter().any(|e| e.id == id) {
                    return id;
                }
                i += 1;
            }
        };
        // links inside the component, between its own nodes
        for e in &inner.edges {
            if let (Some(from), Some(to)) = (renamed.get(&e.from), renamed.get(&e.to)) {
                let id = edge_id(&out);
                out.edges.push(Edge { id, from: from.clone(), from_port: e.from_port.clone(), to: to.clone(), to_port: e.to_port.clone() });
            }
        }
        // links of order: the custom node stands for every node of its component
        let inner_ids: Vec<String> = renamed.values().cloned().collect();
        for outer in def.edges.iter().filter(|e| e.is_control() && (e.to == node.id || e.from == node.id)) {
            for inner_id in &inner_ids {
                let (from, to) = if outer.to == node.id { (outer.from.clone(), inner_id.clone()) } else { (inner_id.clone(), outer.to.clone()) };
                let id = edge_id(&out);
                out.edges.push(Edge { id, from, from_port: outer.from_port.clone(), to, to_port: outer.to_port.clone() });
            }
        }
        // what flows into the custom node goes where its inputs lead
        for outer in def.edges.iter().filter(|e| e.to == node.id && !e.is_control()) {
            if !in_ports.contains(&outer.to_port) {
                return Err(format!("{label} has no input {}", outer.to_port));
            }
            for input in inner.nodes.iter().filter(|n| n.kind == INPUT && port_of(n) == outer.to_port) {
                for e in inner.edges.iter().filter(|e| e.from == input.id) {
                    let Some(to) = renamed.get(&e.to) else {
                        return Err(format!("{label}: an input leads straight to an output, which is not supported"));
                    };
                    let id = edge_id(&out);
                    out.edges.push(Edge { id, from: outer.from.clone(), from_port: outer.from_port.clone(), to: to.clone(), to_port: e.to_port.clone() });
                }
            }
        }
        for port in &in_ports {
            if !def.edges.iter().any(|e| e.to == node.id && &e.to_port == port && !e.is_control()) {
                return Err(format!("{label}: connect its input {port}"));
            }
        }
        // what feeds each output goes where the custom node's port leads
        for port in &out_ports {
            let feeders: Vec<(String, String)> = inner
                .nodes
                .iter()
                .filter(|n| n.kind == OUTPUT && &port_of(n) == port)
                .flat_map(|o| inner.edges.iter().filter(move |e| e.to == o.id))
                .filter_map(|e| renamed.get(&e.from).map(|from| (from.clone(), e.from_port.clone())))
                .collect();
            if feeders.len() != 1 {
                return Err(format!("{label}: its output {port} must be fed by exactly one component inside it"));
            }
            let (from, from_port) = feeders[0].clone();
            if top {
                aliases.insert((node.id.clone(), port.clone()), (from.clone(), from_port.clone()));
            }
            for outer in def.edges.iter().filter(|e| e.from == node.id && &e.from_port == port && !e.is_control()) {
                let id = edge_id(&out);
                out.edges.push(Edge { id, from: from.clone(), from_port: from_port.clone(), to: outer.to.clone(), to_port: outer.to_port.clone() });
            }
        }
        for outer in def.edges.iter().filter(|e| e.from == node.id && !e.is_control()) {
            if !out_ports.contains(&outer.from_port) {
                return Err(format!("{label} has no output {}", outer.from_port));
            }
        }
        let _ = name;
    }
    // the custom node and its own links go
    out.nodes.retain(|n| n.id != node.id);
    out.edges.retain(|e| e.from != node.id && e.to != node.id);
    // a node in it now sits where it sat
    for n in out.nodes.iter_mut() {
        if n.parent.as_deref() == Some(node.id.as_str()) {
            n.parent = node.parent.clone();
        }
    }
    Ok(out)
}

/// A component's definition run on its own (its editor's previews): each
/// input reads the sample rows typed on it (`config.sample`, CSV) and the
/// outputs are left out.
pub fn standalone(def: &Definition) -> Definition {
    let mut out = def.clone();
    let outputs: HashSet<String> = def.nodes.iter().filter(|n| n.kind == OUTPUT).map(|n| n.id.clone()).collect();
    out.nodes.retain(|n| !outputs.contains(&n.id));
    out.edges.retain(|e| !outputs.contains(&e.to));
    for n in &mut out.nodes {
        if n.kind == INPUT {
            n.kind = "source.inline".into();
            let sample = n.config["sample"].as_str().unwrap_or("").to_string();
            n.config = serde_json::json!({ "text": sample });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(v: Value) -> Definition {
        serde_json::from_value(v).unwrap()
    }

    /// in → filter (`${min}`) → out
    fn clean() -> Definition {
        def(json!({
            "nodes": [
                { "id": "i", "type": INPUT, "config": { "port": "in", "sample": "v\n1\n9" } },
                { "id": "f", "type": "transform.filter", "name": "Keep big", "config": { "condition": "v >= ${min}" } },
                { "id": "o", "type": OUTPUT, "config": { "port": "out" } }
            ],
            "edges": [
                { "id": "a", "from": "i", "to": "f" },
                { "id": "b", "from": "f", "to": "o" }
            ],
            "parameters": [{ "name": "min", "default": "5" }]
        }))
    }

    fn library(id: Uuid, d: Definition) -> Library {
        Library { components: HashMap::from([(id, ("Clean".to_string(), d))]) }
    }

    #[test]
    fn a_custom_node_becomes_its_components_nodes() {
        let id = Uuid::now_v7();
        let outer = def(json!({
            "nodes": [
                { "id": "src", "type": "source.inline", "config": { "text": "v\n1" } },
                { "id": "c", "type": format!("custom.{id}"), "name": "Clean", "config": { "params": { "min": "7" } } },
                { "id": "dst", "type": "sink.storage", "config": { "folder": "public", "format": "csv" } }
            ],
            "edges": [
                { "id": "e1", "from": "src", "to": "c" },
                { "id": "e2", "from": "c", "to": "dst" }
            ]
        }));
        let (ins, outs) = ports(&clean());
        assert_eq!((ins, outs), (vec!["in".to_string()], vec!["out".to_string()]));
        assert_eq!(category(&clean()), "transform");
        let x = expand(&outer, &library(id, clean())).unwrap();
        let d = &x.definition;
        assert_eq!(d.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["src", "dst", "c-f"]);
        let f = d.node("c-f").unwrap();
        assert_eq!(f.config["condition"], "v >= 7");
        assert_eq!(f.name, "Clean › Keep big");
        let links: Vec<(&str, &str)> = d.edges.iter().map(|e| (e.from.as_str(), e.to.as_str())).collect();
        assert_eq!(links, [("src", "c-f"), ("c-f", "dst")]);
        assert_eq!(x.outputs[&("c".to_string(), "out".to_string())], ("c-f".to_string(), "out".to_string()));
        // a node without values takes the defaults
        let mut plain = outer.clone();
        plain.nodes[1].config = json!({});
        assert_eq!(expand(&plain, &library(id, clean())).unwrap().definition.node("c-f").unwrap().config["condition"], "v >= 5");
        assert!(d.validate().iter().all(|p| p.level != "error"), "{:?}", d.validate());
    }

    #[test]
    fn components_nest_but_never_hold_themselves() {
        let inner = Uuid::now_v7();
        let outer_id = Uuid::now_v7();
        let wrapper = def(json!({
            "nodes": [
                { "id": "i", "type": INPUT },
                { "id": "k", "type": format!("custom.{inner}") },
                { "id": "o", "type": OUTPUT }
            ],
            "edges": [{ "from": "i", "to": "k" }, { "from": "k", "to": "o" }]
        }));
        let lib = Library {
            components: HashMap::from([(inner, ("Clean".into(), clean())), (outer_id, ("Wrapper".into(), wrapper.clone()))]),
        };
        let pipeline = def(json!({
            "nodes": [
                { "id": "s", "type": "source.inline", "config": { "text": "v\n1" } },
                { "id": "w", "type": format!("custom.{outer_id}") },
                { "id": "d", "type": "sink.storage", "config": { "folder": "public" } }
            ],
            "edges": [{ "from": "s", "to": "w" }, { "from": "w", "to": "d" }]
        }));
        let d = expand(&pipeline, &lib).unwrap().definition;
        assert!(d.node("w-k-f").is_some(), "{:?}", d.nodes.iter().map(|n| &n.id).collect::<Vec<_>>());
        assert_eq!(d.edges.iter().map(|e| (e.from.as_str(), e.to.as_str())).collect::<Vec<_>>(), [("s", "w-k-f"), ("w-k-f", "d")]);

        // a component holding itself
        let mut lib2 = lib.clone();
        let mut looped = wrapper.clone();
        looped.nodes[1].kind = format!("custom.{outer_id}");
        lib2.components.insert(outer_id, ("Wrapper".into(), looped));
        assert!(expand(&pipeline, &lib2).unwrap_err().contains("cannot hold itself"));
    }

    #[test]
    fn links_of_order_reach_every_node_of_a_component() {
        let id = Uuid::now_v7();
        let source_component = def(json!({
            "nodes": [
                { "id": "g", "type": "source.inline", "config": { "text": "v\n1" } },
                { "id": "o", "type": OUTPUT }
            ],
            "edges": [{ "from": "g", "to": "o" }]
        }));
        let outer = def(json!({
            "nodes": [
                { "id": "a", "type": format!("custom.{id}") },
                { "id": "b", "type": format!("custom.{id}") },
                { "id": "da", "type": "sink.storage", "config": { "folder": "x", "format": "csv" } },
                { "id": "db", "type": "sink.storage", "config": { "folder": "x", "format": "csv" } }
            ],
            "edges": [
                { "from": "a", "to": "da" },
                { "from": "b", "to": "db" },
                { "from": "a", "fromPort": "done", "to": "b", "toPort": "after" }
            ]
        }));
        let d = expand(&outer, &library(id, source_component)).unwrap().definition;
        assert!(d.edges.iter().any(|e| e.from == "a-g" && e.to == "b-g" && e.is_control()), "{:?}", d.edges);
        let order: Vec<&str> = d.order().unwrap().iter().map(|n| n.id.as_str()).collect();
        let at = |x: &str| order.iter().position(|o| *o == x).unwrap();
        assert!(at("a-g") < at("b-g"));
    }

    #[test]
    fn a_wrong_use_is_explained() {
        let id = Uuid::now_v7();
        let unlinked = def(json!({
            "nodes": [
                { "id": "c", "type": format!("custom.{id}") },
                { "id": "dst", "type": "sink.storage" }
            ],
            "edges": [{ "from": "c", "to": "dst" }]
        }));
        assert!(expand(&unlinked, &library(id, clean())).unwrap_err().contains("connect its input in"));
        assert!(expand(&unlinked, &Library { components: HashMap::new() }).unwrap_err().contains("deleted"));
        let mut bad = clean();
        bad.nodes.retain(|n| n.kind != INPUT && n.kind != OUTPUT);
        assert!(check_component(&bad).is_err());
        assert!(check_component(&clean()).is_ok());
    }

    #[test]
    fn a_component_previews_on_its_sample_rows() {
        let d = standalone(&clean());
        assert_eq!(d.nodes.len(), 2);
        assert_eq!(d.node("i").unwrap().kind, "source.inline");
        assert_eq!(d.node("i").unwrap().config["text"], "v\n1\n9");
        assert_eq!(d.edges.len(), 1);
    }
}
