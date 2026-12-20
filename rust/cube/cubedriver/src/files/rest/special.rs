//! The connectors of the catalog read with code of their own
//! (`special`): queues and streams, read without being consumed, and APIs
//! whose answers are not pages of JSON.
//!
//! * `kafka`: the newest records of each partition (`rskafka`), with no
//!   consumer group, so no offset is committed;
//! * `kinesis`: each shard read from `${since}` (`GetRecords`, SigV4);
//! * `pubsub`: messages pulled and then given back at once
//!   (`modifyAckDeadline` 0): never acknowledged;
//! * `pulsar`: the newest messages peeked (`examinemessage`), which moves
//!   no subscription;
//! * `crowdstrike`: the event stream read for a moment;
//! * `amplitude`: the export of the window (a zip of gzip NDJSON).

use std::collections::HashSet;
use std::io::Read;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Map, Value};

use super::catalog::Table;
use super::{flatten, Call, RestRemote, Vars};
use crate::error::{DriverError, Result};

/// How long the CrowdStrike stream is read at each refresh.
pub const STREAM_WINDOW: Duration = Duration::from_secs(20);
/// Pulsar messages peeked at most (one call each).
pub const PULSAR_MAX: usize = 1000;

fn special(r: &RestRemote) -> Option<&str> {
    r.config.connector.special.as_deref()
}

/// A message's payload as columns: a JSON object's fields, else `value`.
pub fn payload(bytes: &[u8]) -> Map<String, Value> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(v @ Value::Object(_)) => flatten(&v),
        Ok(other) => {
            let mut m = Map::new();
            m.insert("value".into(), other);
            m
        }
        Err(_) => {
            let mut m = Map::new();
            m.insert("value".into(), Value::String(String::from_utf8_lossy(bytes).into_owned()));
            m
        }
    }
}

fn with_meta(meta: Vec<(&str, Value)>, body: Map<String, Value>) -> Map<String, Value> {
    let mut row: Map<String, Value> = meta.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    row.extend(body);
    row
}

/// The connection test of a special connector; `None`: the generic one.
pub async fn check(r: &RestRemote) -> Option<Result<()>> {
    let vars = r.vars();
    Some(match special(r)? {
        "kafka" => kafka_client(r, &vars).await.map(|_| ()),
        "kinesis" => kinesis(r, &vars, "ListStreams", &json!({"Limit": 1})).await.map(|_| ()),
        "pubsub" => {
            let path = vars.render_path("/projects/${project}/subscriptions").unwrap_or_default();
            let mut call = Call::get(format!("{}{path}", r.config.connector.base));
            call.query.push(("pageSize".into(), "1".into()));
            r.send(&call, &vars, "subscriptions").await.map(|_| ())
        }
        "pulsar" => {
            let call = pulsar_call(r, &vars, "/admin/v2/clusters");
            r.send(&call, &vars, "clusters").await.map(|_| ())
        }
        _ => return None,
    })
}

/// A special table's rows; `None`: the generic engine reads it.
pub async fn rows(r: &RestRemote, table: &Table, vars: &Vars) -> Option<Result<Vec<Map<String, Value>>>> {
    Some(match special(r)? {
        "kafka" => kafka_rows(r, vars).await,
        "kinesis" => kinesis_rows(r, vars).await,
        "pubsub" => pubsub_rows(r, vars).await,
        "pulsar" => pulsar_rows(r, vars).await,
        "crowdstrike" if table.name == "events" => crowdstrike_rows(r, vars).await,
        "amplitude" if table.name == "events" => amplitude_rows(r, vars).await,
        _ => return None,
    })
}

// --- Kafka ---------------------------------------------------------------

async fn kafka_client(r: &RestRemote, vars: &Vars) -> Result<rskafka::client::Client> {
    let brokers: Vec<String> =
        vars.get("brokers").unwrap_or_default().split(',').map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect();
    if brokers.is_empty() {
        return Err(DriverError::Config("Kafka needs brokers (host:9092)".into()));
    }
    let mut builder = rskafka::client::ClientBuilder::new(brokers).client_id("Cube");
    if matches!(vars.get("tls").unwrap_or_default().to_ascii_lowercase().as_str(), "true" | "1" | "yes") {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| DriverError::Config(format!("Kafka TLS: {e}")))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        builder = builder.tls_config(std::sync::Arc::new(tls));
    }
    let user = vars.get("user").unwrap_or_default();
    if !user.is_empty() {
        let credentials = rskafka::client::Credentials::new(user, vars.get("password").unwrap_or_default());
        let mechanism = vars.get("sasl").unwrap_or_default().to_ascii_lowercase().replace('_', "-");
        builder = builder.sasl_config(match mechanism.as_str() {
            "scram-sha-256" => rskafka::client::SaslConfig::ScramSha256(credentials),
            "scram-sha-512" => rskafka::client::SaslConfig::ScramSha512(credentials),
            "plain" | "" => rskafka::client::SaslConfig::Plain(credentials),
            other => return Err(DriverError::Config(format!("Kafka SASL {other}: plain, scram-sha-256 or scram-sha-512"))),
        });
    }
    let client = tokio::time::timeout(Duration::from_secs(30), builder.build())
        .await
        .map_err(|_| r.error("the brokers did not answer in 30 s"))?
        .map_err(|e| r.error(e))?;
    Ok(client)
}

async fn kafka_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    use rskafka::client::partition::{OffsetAt, UnknownTopicHandling};
    let topic = vars.get("item").unwrap_or_default();
    let client = kafka_client(r, vars).await?;
    let topics = client.list_topics().await.map_err(|e| r.error(e))?;
    let partitions: Vec<i32> = topics
        .into_iter()
        .find(|t| t.name == topic)
        .ok_or_else(|| r.error(format!("no topic {topic} (404)")))?
        .partitions
        .into_iter()
        .collect();
    let per = (r.config.max_rows / partitions.len().max(1)).max(1) as i64;
    let mut out = Vec::new();
    for p in partitions {
        let pc = client.partition_client(topic.clone(), p, UnknownTopicHandling::Error).await.map_err(|e| r.error(e))?;
        let latest = pc.get_offset(OffsetAt::Latest).await.map_err(|e| r.error(e))?;
        let earliest = pc.get_offset(OffsetAt::Earliest).await.map_err(|e| r.error(e))?;
        let mut offset = earliest.max(latest - per);
        while offset < latest {
            let (records, _) = pc.fetch_records(offset, 1..10_000_000, 1_000).await.map_err(|e| r.error(e))?;
            if records.is_empty() {
                break;
            }
            for rec in records {
                offset = rec.offset + 1;
                let key = rec.record.key.as_deref().map(|k| Value::String(String::from_utf8_lossy(k).into_owned())).unwrap_or(Value::Null);
                out.push(with_meta(
                    vec![
                        ("_partition", json!(p)),
                        ("_offset", json!(rec.offset)),
                        ("_timestamp", json!(rec.record.timestamp.to_rfc3339())),
                        ("_key", key),
                    ],
                    payload(rec.record.value.as_deref().unwrap_or_default()),
                ));
            }
        }
    }
    Ok(out)
}

// --- Kinesis -------------------------------------------------------------

async fn kinesis(r: &RestRemote, vars: &Vars, action: &str, body: &Value) -> Result<Value> {
    let mut call = Call::get(format!("{}/", vars.render(&r.config.connector.base)?)).json(body);
    call.headers.retain(|(k, _)| k != "Content-Type");
    call.headers.push(("Content-Type".into(), "application/x-amz-json-1.1".into()));
    call.headers.push(("X-Amz-Target".into(), format!("Kinesis_20131202.{action}")));
    let answer = r.send(&call, vars, action).await?;
    serde_json::from_slice(&answer.body).map_err(|_| r.error(format!("{action}: the answer is not JSON")))
}

async fn kinesis_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    let stream = vars.get("item").unwrap_or_default();
    let shards = kinesis(r, vars, "ListShards", &json!({"StreamName": stream})).await?;
    let since: i64 = vars.get("since_epoch").and_then(|s| s.parse().ok()).unwrap_or_default();
    let mut out = Vec::new();
    for shard in shards["Shards"].as_array().cloned().unwrap_or_default() {
        let id = shard["ShardId"].as_str().unwrap_or_default().to_string();
        let start = kinesis(
            r,
            vars,
            "GetShardIterator",
            &json!({"StreamName": stream, "ShardId": id, "ShardIteratorType": "AT_TIMESTAMP", "Timestamp": since}),
        )
        .await?;
        let mut iterator = start["ShardIterator"].as_str().map(str::to_string);
        let mut calls = 0;
        while let Some(it) = iterator.take() {
            calls += 1;
            let page = kinesis(r, vars, "GetRecords", &json!({"ShardIterator": it, "Limit": 10000})).await?;
            let records = page["Records"].as_array().cloned().unwrap_or_default();
            for rec in &records {
                let data = base64::engine::general_purpose::STANDARD.decode(rec["Data"].as_str().unwrap_or_default()).unwrap_or_default();
                out.push(with_meta(
                    vec![
                        ("_shard", json!(id)),
                        ("_sequence", rec["SequenceNumber"].clone()),
                        ("_partition_key", rec["PartitionKey"].clone()),
                        ("_arrival", rec["ApproximateArrivalTimestamp"].clone()),
                    ],
                    payload(&data),
                ));
            }
            let behind = page["MillisBehindLatest"].as_i64().unwrap_or(0);
            if out.len() >= r.config.max_rows || (records.is_empty() && behind == 0) || calls > 2000 {
                break;
            }
            iterator = page["NextShardIterator"].as_str().map(str::to_string);
        }
        if out.len() >= r.config.max_rows {
            break;
        }
    }
    out.truncate(r.config.max_rows);
    Ok(out)
}

// --- Pub/Sub -------------------------------------------------------------

async fn pubsub_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    let base = r.config.connector.base.clone();
    let path = vars.render_path("/projects/${project}/subscriptions/${item}")?;
    // Giving a message back counts as a failed delivery: with a dead-letter
    // policy, reading every hour would move messages off the subscription.
    let info = r.send(&Call::get(format!("{base}{path}")), vars, "subscription").await?;
    let info: Value = serde_json::from_slice(&info.body).unwrap_or(Value::Null);
    if info.get("deadLetterPolicy").is_some_and(|p| !p.is_null()) {
        return Err(r.error(format!(
            "subscription {} has a dead-letter policy: reading it would count as failed deliveries and move messages to the dead-letter topic; \
             create a subscription only for reading (a copy of the topic's)",
            vars.get("item").unwrap_or_default()
        )));
    }
    let mut seen = HashSet::new();
    let mut held: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let result: Result<()> = async {
        for _ in 0..1000 {
            let call = Call::get(format!("{base}{path}:pull")).json(&json!({"maxMessages": 1000}));
            let answer = r.send(&call, vars, "pull").await?;
            let page: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
            let received = page["receivedMessages"].as_array().cloned().unwrap_or_default();
            let mut new = 0;
            for m in &received {
                if let Some(ack) = m["ackId"].as_str() {
                    held.push(ack.to_string());
                }
                let msg = &m["message"];
                let id = msg["messageId"].as_str().unwrap_or_default().to_string();
                if !seen.insert(id.clone()) {
                    continue;
                }
                new += 1;
                let data = base64::engine::general_purpose::STANDARD.decode(msg["data"].as_str().unwrap_or_default()).unwrap_or_default();
                out.push(with_meta(
                    vec![
                        ("_message_id", json!(id)),
                        ("_publish_time", msg["publishTime"].clone()),
                        ("_ordering_key", msg["orderingKey"].clone()),
                        ("_attributes", Value::String(msg["attributes"].to_string())),
                    ],
                    payload(&data),
                ));
            }
            if new == 0 || out.len() >= r.config.max_rows {
                break;
            }
        }
        Ok(())
    }
    .await;
    // Every message pulled goes back to the subscription at once.
    for chunk in held.chunks(1000) {
        let call = Call::get(format!("{base}{path}:modifyAckDeadline")).json(&json!({"ackIds": chunk, "ackDeadlineSeconds": 0}));
        if let Err(e) = r.send(&call, vars, "modifyAckDeadline").await {
            log::warn!("Pub/Sub: messages not given back at once (they return when their deadline ends): {e}");
        }
    }
    result?;
    out.truncate(r.config.max_rows);
    Ok(out)
}

// --- Pulsar --------------------------------------------------------------

fn pulsar_call(r: &RestRemote, vars: &Vars, path: &str) -> Call {
    let mut call = Call::get(format!("{}{path}", vars.render(&r.config.connector.base).unwrap_or_default().trim_end_matches('/')));
    let token = vars.get("token").unwrap_or_default();
    if !token.is_empty() {
        call.headers.push(("Authorization".into(), format!("Bearer {token}")));
    }
    call
}

async fn pulsar_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    let topic = vars.get("item").unwrap_or_default();
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() != 3 {
        return Err(DriverError::Config(format!("Pulsar topic {topic}: tenant/namespace/topic")));
    }
    let path = format!("/admin/v2/persistent/{}/{}/{}/examinemessage", super::path_encode(parts[0]), super::path_encode(parts[1]), super::path_encode(parts[2]));
    let mut out = Vec::new();
    for position in 1..=r.config.max_rows.min(PULSAR_MAX) {
        let mut call = pulsar_call(r, vars, &path);
        call.query.push(("initialPosition".into(), "latest".into()));
        call.query.push(("messagePosition".into(), position.to_string()));
        let answer = match r.send(&call, vars, "examinemessage").await {
            Ok(a) => a,
            Err(e) if position > 1 && e.to_string().contains("(404)") || e.to_string().contains("(412)") => break,
            Err(e) => return Err(e),
        };
        let header = |name: &str| answer.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| Value::String(v.clone())).unwrap_or(Value::Null);
        let properties: Map<String, Value> = answer
            .headers
            .iter()
            .filter_map(|(k, v)| k.to_ascii_lowercase().strip_prefix("x-pulsar-property-").map(|p| (p.to_string(), Value::String(v.clone()))))
            .collect();
        out.push(with_meta(
            vec![
                ("_position", json!(position)),
                ("_message_id", header("X-Pulsar-Message-ID")),
                ("_publish_time", header("X-Pulsar-publish-time")),
                ("_key", header("X-Pulsar-partition-key")),
                ("_properties", Value::String(Value::Object(properties).to_string())),
            ],
            payload(&answer.body),
        ));
    }
    Ok(out)
}

// --- CrowdStrike ---------------------------------------------------------

async fn crowdstrike_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    let base = vars.render(&r.config.connector.base)?;
    let mut call = Call::get(format!("{base}/sensors/entities/datafeed/v2"));
    call.query.push(("appId".into(), vars.get("app_id").unwrap_or_else(|| "cube".into())));
    call.query.push(("format".into(), "json".into()));
    let answer = r.send(&call, vars, "datafeed").await?;
    let feeds: Value = serde_json::from_slice(&answer.body).map_err(|_| r.error("datafeed: the answer is not JSON"))?;
    let mut out = Vec::new();
    for feed in feeds["resources"].as_array().cloned().unwrap_or_default() {
        let (Some(url), Some(token)) = (feed["dataFeedURL"].as_str(), feed.pointer("/sessionToken/token").and_then(Value::as_str)) else {
            continue;
        };
        let mut response = r
            .http
            .get(super::redirected(url, &r.redirect))
            .header("Authorization", format!("Token {token}"))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| r.error(format!("event stream: {}", e.without_url())))?;
        if !response.status().is_success() {
            return Err(r.error(format!("event stream ({})", response.status().as_u16())));
        }
        let until = Instant::now() + STREAM_WINDOW;
        let mut pending = Vec::new();
        while out.len() < r.config.max_rows {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match tokio::time::timeout(left, response.chunk()).await {
                Ok(Ok(Some(bytes))) => {
                    pending.extend_from_slice(&bytes);
                    while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        if let Ok(v @ Value::Object(_)) = serde_json::from_slice::<Value>(&line) {
                            out.push(flatten(&v));
                        }
                    }
                }
                _ => break,
            }
        }
    }
    Ok(out)
}

// --- Amplitude -----------------------------------------------------------

/// The events of an Amplitude export: a zip of gzip NDJSON files, read
/// line by line and no further than `max` events.
pub fn amplitude_events(zip_bytes: &[u8], max: usize) -> Result<Vec<Map<String, Value>>> {
    use std::io::BufRead;
    let bad = |e: &dyn std::fmt::Display| DriverError::Query(format!("Amplitude export: {e}"));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).map_err(|e| bad(&e))?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let gzipped = archive.by_index(i).map_err(|e| bad(&e))?.name().ends_with(".gz");
        let entry = archive.by_index(i).map_err(|e| bad(&e))?;
        let reader: Box<dyn BufRead + '_> = if gzipped {
            Box::new(std::io::BufReader::new(flate2::read::GzDecoder::new(entry)))
        } else {
            Box::new(std::io::BufReader::new(entry))
        };
        for line in reader.lines() {
            let line = line.map_err(|e| bad(&e))?;
            if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&line) {
                out.push(flatten(&v));
                if out.len() >= max {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

async fn amplitude_rows(r: &RestRemote, vars: &Vars) -> Result<Vec<Map<String, Value>>> {
    let mut call = Call::get(format!("{}/api/2/export", vars.render(&r.config.connector.base)?));
    // At most a day back: a month's export of a large project is gigabytes.
    let since = (vars.now - chrono::Duration::days(vars.days.clamp(0, 1))).format("%Y%m%dT%H").to_string();
    call.query.push(("start".into(), since));
    call.query.push(("end".into(), vars.get("now_compact").unwrap_or_default()));
    match r.send(&call, vars, "export").await {
        Ok(answer) => amplitude_events(&answer.body, r.config.max_rows),
        // 404: no event in the window.
        Err(e) if e.to_string().contains("(404)") => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}
