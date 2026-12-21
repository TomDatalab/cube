//! Kafka for the pipelines (`rskafka`, pure Rust): the client of a
//! component's config, publishing rows and consuming a topic.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rskafka::client::partition::{OffsetAt, PartitionClient, UnknownTopicHandling};
use rskafka::client::{Client, ClientBuilder, Credentials, SaslConfig};
use rskafka::record::Record;
use serde_json::Value;

fn text<'a>(config: &'a Value, key: &str) -> &'a str {
    config[key].as_str().map(str::trim).unwrap_or("")
}

/// The client of `config` (`brokers` comma separated, `tls`, `user`,
/// `password`, `sasl`).
pub async fn client(config: &Value) -> Result<Client, String> {
    let brokers: Vec<String> = text(config, "brokers").split(',').map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect();
    if brokers.is_empty() {
        return Err("Kafka: list the brokers (host:9092)".into());
    }
    let mut builder = ClientBuilder::new(brokers).client_id("cube-pipelines");
    if config["tls"].as_bool().unwrap_or(false) {
        use tokio_rustls::rustls;
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("Kafka TLS: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        builder = builder.tls_config(Arc::new(tls));
    }
    let user = text(config, "user");
    if !user.is_empty() {
        let credentials = Credentials::new(user.to_string(), text(config, "password").to_string());
        builder = builder.sasl_config(match text(config, "sasl").to_ascii_lowercase().replace('_', "-").as_str() {
            "scram-sha-256" => SaslConfig::ScramSha256(credentials),
            "scram-sha-512" => SaslConfig::ScramSha512(credentials),
            _ => SaslConfig::Plain(credentials),
        });
    }
    tokio::time::timeout(Duration::from_secs(30), builder.build())
        .await
        .map_err(|_| "Kafka: the brokers did not answer in 30 s".to_string())?
        .map_err(|e| format!("Kafka: {e}"))
}

/// The partitions of `topic`.
pub async fn partitions(client: &Client, topic: &str) -> Result<Vec<i32>, String> {
    let topics = client.list_topics().await.map_err(|e| format!("Kafka: {e}"))?;
    let t = topics.into_iter().find(|t| t.name == topic).ok_or_else(|| format!("Kafka: no topic {topic}"))?;
    Ok(t.partitions.into_iter().collect())
}

/// Publishes the JSON `messages`, spread over the topic's partitions.
pub struct Producer {
    clients: Vec<PartitionClient>,
    next: usize,
}

impl Producer {
    pub async fn open(config: &Value) -> Result<Producer, String> {
        let topic = text(config, "topic").to_string();
        let client = client(config).await?;
        let mut clients = Vec::new();
        for p in partitions(&client, &topic).await? {
            clients.push(client.partition_client(topic.clone(), p, UnknownTopicHandling::Retry).await.map_err(|e| format!("Kafka: {e}"))?);
        }
        if clients.is_empty() {
            return Err(format!("Kafka: topic {topic} has no partition"));
        }
        Ok(Producer { clients, next: 0 })
    }

    pub async fn send(&mut self, messages: Vec<String>) -> Result<(), String> {
        if messages.is_empty() {
            return Ok(());
        }
        let now = chrono::Utc::now();
        let records: Vec<Record> = messages
            .into_iter()
            .map(|m| Record { key: None, value: Some(m.into_bytes()), headers: BTreeMap::new(), timestamp: now })
            .collect();
        let pc = &self.clients[self.next % self.clients.len()];
        self.next += 1;
        pc.produce(records, Default::default()).await.map_err(|e| format!("Kafka: {e}"))?;
        Ok(())
    }
}

/// Reads a topic from where `startFrom` says, partition by partition.
pub struct Consumer {
    parts: Vec<(PartitionClient, i64)>,
}

impl Consumer {
    pub async fn open(config: &Value) -> Result<Consumer, String> {
        let topic = text(config, "topic").to_string();
        let client = client(config).await?;
        let earliest = text(config, "startFrom") == "earliest";
        let mut parts = Vec::new();
        for p in partitions(&client, &topic).await? {
            let pc = client.partition_client(topic.clone(), p, UnknownTopicHandling::Retry).await.map_err(|e| format!("Kafka: {e}"))?;
            let offset = pc.get_offset(if earliest { OffsetAt::Earliest } else { OffsetAt::Latest }).await.map_err(|e| format!("Kafka: {e}"))?;
            parts.push((pc, offset));
        }
        Ok(Consumer { parts })
    }

    /// The messages that arrived since the last call (waits up to
    /// `wait_ms` per partition), with their partition, offset and time.
    pub async fn poll(&mut self, wait_ms: i32, max: usize) -> Result<Vec<(i32, i64, String, Vec<u8>)>, String> {
        let mut out = Vec::new();
        for (pc, offset) in &mut self.parts {
            let (records, _) = pc.fetch_records(*offset, 1..10_000_000, wait_ms).await.map_err(|e| format!("Kafka: {e}"))?;
            for r in records {
                *offset = r.offset + 1;
                out.push((pc.partition(), r.offset, r.record.timestamp.to_rfc3339(), r.record.value.unwrap_or_default()));
                if out.len() >= max {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }
}
