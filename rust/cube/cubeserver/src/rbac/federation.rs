//! One federated data source per organization: a virtual data source
//! (`<slug>__federado`, db_type `federated`) over all of its connections,
//! which a cube joining tables of several connections reads.
//!
//! It is not a row of `data_sources` or `connections`: the server declares
//! it at start-up (the process restarts when a connection is added or
//! removed), so it never shows up as an editable connection.

use std::collections::{BTreeMap, HashMap};

use cubeconfig::data_source::key_by_data_source;

/// The db_type of a federated data source.
pub const FEDERATED_DB_TYPE: &str = "federated";

/// The variable (as `default` names it) listing a federated data source's
/// connections, comma-separated.
pub const FEDERATION_SOURCES_VAR: &str = "CUBEJS_FEDERATION_SOURCES";

/// The federated data source of the organization `slug`.
pub fn federated_name(slug: &str) -> String {
    format!("{}{FEDERATED_SUFFIX}", slug.replace('-', "_"))
}

/// What ends every federated data source's name.
pub const FEDERATED_SUFFIX: &str = "__federado";

/// Whether `name` is a federated data source's name.
pub fn is_federated_name(name: &str) -> bool {
    name.ends_with(FEDERATED_SUFFIX)
}

/// Each organization's federated data source and its connections (sorted),
/// from `(connection, organization slug)` pairs. An organization without
/// connections has none; a federated name given as a connection is skipped
/// (a federated source never reads another one).
pub fn federated_sources(connections: &[(String, String)]) -> BTreeMap<String, Vec<String>> {
    let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (connection, slug) in connections {
        if is_federated_name(connection) {
            continue;
        }
        sources
            .entry(federated_name(slug))
            .or_default()
            .push(connection.clone());
    }
    for list in sources.values_mut() {
        list.sort();
        list.dedup();
    }
    sources
}

/// The variables a driver reads for `sources`:
/// `CUBEJS_DS_<NAME>_DB_TYPE=federated` and
/// `CUBEJS_DS_<NAME>_FEDERATION_SOURCES=a,b`.
pub fn federation_env(sources: &BTreeMap<String, Vec<String>>) -> HashMap<String, String> {
    sources
        .iter()
        .flat_map(|(name, connections)| {
            [
                (key_by_data_source("CUBEJS_DB_TYPE", name), FEDERATED_DB_TYPE.to_string()),
                (key_by_data_source(FEDERATION_SOURCES_VAR, name), connections.join(",")),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(conn: &str, slug: &str) -> (String, String) {
        (conn.to_string(), slug.to_string())
    }

    #[test]
    fn every_organization_with_connections_has_one_federated_source() {
        let sources = federated_sources(&[
            pair("bossa_sfdb", "bossa"),
            pair("sofiadb", "digital"),
            pair("bossa", "bossa"),
        ]);
        let expected: BTreeMap<String, Vec<String>> = [
            ("bossa__federado".to_string(), vec!["bossa".to_string(), "bossa_sfdb".to_string()]),
            ("digital__federado".to_string(), vec!["sofiadb".to_string()]),
        ]
        .into();
        assert_eq!(sources, expected);
        assert!(federated_sources(&[]).is_empty());
    }

    #[test]
    fn a_federated_name_is_never_a_source() {
        let sources = federated_sources(&[pair("bossa", "bossa"), pair("bossa__federado", "bossa")]);
        assert_eq!(sources["bossa__federado"], vec!["bossa".to_string()]);
    }

    #[test]
    fn hyphens_become_underscores() {
        assert_eq!(federated_name("minha-org"), "minha_org__federado");
        assert!(is_federated_name("minha_org__federado"));
        assert!(!is_federated_name("bossa"));
    }

    #[test]
    fn the_env_declares_type_and_sources() {
        let sources: BTreeMap<String, Vec<String>> = [(
            "bossa__federado".to_string(),
            vec!["bossa".to_string(), "bossa_sfdb".to_string()],
        )]
        .into();
        let env = federation_env(&sources);
        assert_eq!(env.len(), 2);
        assert_eq!(env["CUBEJS_DS_BOSSA__FEDERADO_DB_TYPE"], "federated");
        assert_eq!(env["CUBEJS_DS_BOSSA__FEDERADO_FEDERATION_SOURCES"], "bossa,bossa_sfdb");
    }
}
