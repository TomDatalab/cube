//! Streaming pipelines: collectors receive events (Kafka, WebSocket, HTTP
//! polling) into a bounded buffer, and every `windowSeconds` the buffered
//! events go through the pipeline as one micro-batch (DuckDB, vectorized).
//! Batch sources of a streaming pipeline (a lookup table) load once.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, Notify};

use super::definition::{component, display, Category, Node};
use super::engine::{self, log, Executor, StreamBatch};

/// How a run is asked to stop.
#[derive(Debug, Default)]
pub struct Cancel {
    pub flag: AtomicBool,
    pub notify: Notify,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

type Record = Map<String, Value>;

fn received() -> Value {
    Value::String(chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string())
}

/// The records of one message: JSON (an object, a list of them, or those at
/// `recordPath`), CSV (`c1`, `c2`...) or text (`value`).
pub fn message_records(payload: &[u8], format: &str, record_path: &str) -> Vec<Record> {
    let text = String::from_utf8_lossy(payload);
    match format {
        "text" => vec![Map::from_iter([("value".to_string(), Value::String(text.into_owned()))])],
        "csv" => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split(',').enumerate().map(|(i, v)| (format!("c{}", i + 1), Value::String(v.trim().to_string()))).collect())
            .collect(),
        _ => match serde_json::from_str::<Value>(&text) {
            Ok(v) => super::formats::json_records(&v, record_path).unwrap_or_else(|_| match v {
                Value::Object(m) => vec![m],
                other => vec![Map::from_iter([("value".to_string(), other)])],
            }),
            Err(_) => vec![Map::from_iter([("value".to_string(), Value::String(text.into_owned()))])],
        },
    }
}

/// Receives the events of one stream source in the background.
pub struct Collector {
    pub node: String,
    rx: mpsc::Receiver<Record>,
    pub dropped: Arc<AtomicU64>,
    pub errors: mpsc::UnboundedReceiver<String>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Collector {
    /// The events received since the last call.
    pub fn drain(&mut self, max: usize) -> Vec<Record> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.rx.try_recv() {
                Ok(r) => out.push(r),
                Err(_) => break,
            }
        }
        out
    }
}

struct Sink {
    tx: mpsc::Sender<Record>,
    dropped: Arc<AtomicU64>,
    errors: mpsc::UnboundedSender<String>,
}

impl Sink {
    fn push(&self, mut r: Record) {
        r.entry("_received_at").or_insert_with(received);
        if self.tx.try_send(r).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn error(&self, e: String) {
        let _ = self.errors.send(e);
    }
}

/// Starts the collector of a stream source (not `stream.generator`).
pub async fn collector(node: &Node, buffer: usize, private: bool) -> Result<Collector, String> {
    let (tx, rx) = mpsc::channel(buffer.max(1));
    let (etx, erx) = mpsc::unbounded_channel();
    let dropped = Arc::new(AtomicU64::new(0));
    let sink = Sink { tx, dropped: dropped.clone(), errors: etx };
    let c = node.config.clone();
    let str_of = |k: &str| c[k].as_str().map(str::trim).unwrap_or("").to_string();
    let format = str_of("format");
    let record_path = str_of("recordPath");
    let task = match node.kind.as_str() {
        "stream.kafka" => {
            let mut consumer = super::kafka::Consumer::open(&c).await?;
            tokio::spawn(async move {
                loop {
                    match consumer.poll(500, 10_000).await {
                        Ok(messages) => {
                            if messages.is_empty() {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                            }
                            for (partition, offset, at, payload) in messages {
                                for mut r in message_records(&payload, &format, &record_path) {
                                    r.insert("_partition".into(), json!(partition));
                                    r.insert("_offset".into(), json!(offset));
                                    r.insert("_timestamp".into(), json!(at));
                                    sink.push(r);
                                }
                            }
                        }
                        Err(e) => {
                            sink.error(e);
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
            })
        }
        "stream.websocket" => {
            let url = engine::check_url(&str_of("url"), &["ws", "wss"], private).await?;
            let subscribe = str_of("subscribe");
            tokio::spawn(async move {
                let mut backoff = 1u64;
                loop {
                    match tokio_tungstenite::connect_async(url.as_str()).await {
                        Ok((mut ws, _)) => {
                            backoff = 1;
                            if !subscribe.is_empty() {
                                if let Err(e) = ws.send(tokio_tungstenite::tungstenite::Message::text(subscribe.clone())).await {
                                    sink.error(format!("WebSocket: {e}"));
                                }
                            }
                            while let Some(msg) = ws.next().await {
                                use tokio_tungstenite::tungstenite::Message;
                                match msg {
                                    Ok(Message::Text(t)) => message_records(t.as_bytes(), &format, &record_path).into_iter().for_each(|r| sink.push(r)),
                                    Ok(Message::Binary(b)) => message_records(&b, &format, &record_path).into_iter().for_each(|r| sink.push(r)),
                                    Ok(Message::Close(_)) => break,
                                    Ok(_) => {}
                                    Err(e) => {
                                        sink.error(format!("WebSocket: {e}"));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => sink.error(format!("WebSocket: {e}")),
                    }
                    tokio::time::sleep(Duration::from_secs(backoff)).await;
                    backoff = (backoff * 2).min(30);
                }
            })
        }
        "stream.http_poll" => {
            let url = engine::check_url(&str_of("url"), &["http", "https"], private).await?;
            let every = c["intervalSeconds"].as_u64().or_else(|| c["intervalSeconds"].as_str().and_then(|s| s.parse().ok())).unwrap_or(5).max(1);
            let fmt = if format.is_empty() { "json".to_string() } else { format };
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(every));
                loop {
                    tick.tick().await;
                    match engine::http_call(&c, &url).await.and_then(|body| engine::body_records(&body, &fmt, &record_path)) {
                        Ok(records) => records.into_iter().for_each(|r| sink.push(r)),
                        Err(e) => sink.error(e),
                    }
                }
            })
        }
        other => return Err(format!("{other} is not a collected stream")),
    };
    Ok(Collector { node: node.id.clone(), rx, dropped, errors: erx, task })
}

fn window_label(n: u64, at: chrono::DateTime<chrono::Utc>) -> String {
    format!("{}-w{n}", at.format("%Y%m%dT%H%M%S"))
}

/// Runs a streaming pipeline until it is cancelled or its maximum runtime
/// passes; the last buffered events go through before it ends.
pub async fn run(ex: &mut Executor, cancel: &Cancel) -> Result<(), String> {
    let order: Vec<Node> = ex.def.order().map_err(|_| "The links make a cycle".to_string())?.into_iter().cloned().collect();
    let window = Duration::from_secs(ex.def.streaming.window_seconds.clamp(1, 3600));
    let max_events = ex.def.streaming.max_buffered_events.clamp(100, 5_000_000) as usize;
    let deadline = match ex.def.streaming.max_runtime_minutes {
        0 => None,
        m => Some(Instant::now() + Duration::from_secs(m * 60)),
    };
    let stream_nodes: Vec<&Node> = order.iter().filter(|n| component(&n.kind).map(|c| c.category) == Some(Category::Stream)).collect();
    let batch_sources: Vec<&Node> = order.iter().filter(|n| component(&n.kind).map(|c| c.category) == Some(Category::Source)).collect();

    // lookup sources load once
    for n in &batch_sources {
        ex.node(n).await.map_err(|e| format!("{}: {e}", display(n)))?;
    }
    let private = ex.io.private_network();
    let mut collectors = Vec::new();
    for n in &stream_nodes {
        if n.kind != "stream.generator" {
            collectors.push(collector(n, max_events, private).await.map_err(|e| format!("{}: {e}", display(n)))?);
            log(&ex.progress, "info", Some(&n.id), format!("{} connected", display(n)));
        }
    }
    let mut generated: u64 = 0;
    let mut n_window: u64 = 0;
    let mut last = Instant::now();
    loop {
        let stop_at = deadline.map(tokio::time::Instant::from_std);
        let finishing = tokio::select! {
            _ = tokio::time::sleep(window) => false,
            _ = cancel.notify.notified() => true,
            _ = async { match stop_at { Some(t) => tokio::time::sleep_until(t).await, None => std::future::pending().await } } => true,
        } || cancel.is_cancelled();
        let elapsed = last.elapsed().as_secs_f64().max(0.001);
        last = Instant::now();
        let mut events = 0u64;
        for col in &mut collectors {
            while let Ok(e) = col.errors.try_recv() {
                log(&ex.progress, "warn", Some(&col.node), e);
            }
            let records = col.drain(max_events);
            events += records.len() as u64;
            ex.stream_batches.insert(col.node.clone(), StreamBatch::Records(records));
        }
        for n in stream_nodes.iter().filter(|n| n.kind == "stream.generator") {
            let eps = n.config["eventsPerSecond"].as_f64().or_else(|| n.config["eventsPerSecond"].as_str().and_then(|s| s.parse().ok())).unwrap_or(10.0).clamp(0.0, 1_000_000.0);
            let rows = ((eps * elapsed).round() as u64).min(max_events as u64);
            ex.stream_batches.insert(n.id.clone(), StreamBatch::Generate { rows, offset: generated });
            generated += rows;
            events += rows;
        }
        let dropped: u64 = collectors.iter().map(|c| c.dropped.swap(0, Ordering::Relaxed)).sum();
        if dropped > 0 {
            log(&ex.progress, "warn", None, format!("{dropped} events dropped: the buffer (maxBufferedEvents = {max_events}) was full"));
        }
        if events > 0 {
            n_window += 1;
            ex.window = Some(window_label(n_window, chrono::Utc::now()));
            for n in &order {
                if batch_sources.iter().any(|b| b.id == n.id) || super::engine::is_notification(n) {
                    continue;
                }
                if let Err(e) = ex.node(n).await {
                    set_failed(ex, n, &e);
                    let failure = format!("{}: {e}", display(n));
                    ex.notify_failure(&failure).await;
                    return Err(failure);
                }
            }
        }
        ex.stream_batches.clear();
        {
            let mut p = ex.progress.lock().unwrap_or_else(|e| e.into_inner());
            p.events += events;
            if events > 0 {
                p.windows += 1;
            }
            p.last_window_events = events;
            p.last_window_at = Some(chrono::Utc::now().to_rfc3339());
            for col in &collectors {
                if let Some(m) = p.nodes.get_mut(&col.node) {
                    m.events = m.rows.unwrap_or(0);
                }
            }
            p.events_per_second = events as f64 / elapsed;
        }
        if finishing {
            break;
        }
    }
    log(&ex.progress, "info", None, format!("Stream stopped after {n_window} windows"));
    // the notifications go once, when the stream stops
    ex.window = None;
    for n in order.iter().filter(|n| super::engine::is_notification(n) && super::notify::when(n) != "failure") {
        if let Err(e) = ex.node(n).await {
            set_failed(ex, n, &e);
        }
    }
    ex.skip_failure_notifications();
    Ok(())
}

fn set_failed(ex: &Executor, node: &Node, e: &str) {
    let mut p = ex.progress.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = p.nodes.get_mut(&node.id) {
        m.status = "failed".into();
        m.error = Some(e.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipelines::definition::Definition;
    use crate::pipelines::engine::tests::{names, workdir, FakeIo};

    #[test]
    fn messages_become_records() {
        assert_eq!(message_records(br#"{"a":1}"#, "json", "").len(), 1);
        assert_eq!(message_records(br#"{"data":[{"a":1},{"a":2}]}"#, "json", "data").len(), 2);
        assert_eq!(message_records(b"x,y\n", "csv", "")[0]["c2"], json!("y"));
        assert_eq!(message_records(b"hello", "text", "")[0]["value"], json!("hello"));
        assert_eq!(message_records(b"not json", "json", "")[0]["value"], json!("not json"));
    }

    #[tokio::test]
    async fn a_simulated_stream_is_windowed_into_files_until_it_is_stopped() {
        let io = Arc::new(FakeIo::default());
        let def: Definition = serde_json::from_value(json!({
            "mode": "streaming",
            "streaming": { "windowSeconds": 1, "maxRuntimeMinutes": 0 },
            "nodes": [
                { "id": "g", "type": "stream.generator", "config": { "eventsPerSecond": 200, "columns": [{ "name": "sensor", "kind": "choice", "values": "A,B" }, { "name": "t", "kind": "random_float", "min": 10, "max": 20 }] } },
                { "id": "w", "type": "stream.window", "config": { "size": "1 minute", "groupBy": ["sensor"], "measures": [{ "column": "t", "fn": "avg", "as": "mean" }, { "fn": "count", "as": "events" }] } },
                { "id": "o", "type": "sink.storage", "config": { "folder": "lake", "fileName": "sensors", "format": "csv" } }
            ],
            "edges": [{ "from": "g", "to": "w" }, { "from": "w", "to": "o" }]
        }))
        .unwrap();
        let progress: engine::Shared = Default::default();
        let mut ex = Executor::new(io.clone(), def, progress.clone(), names(), false, workdir()).unwrap();
        let cancel = Arc::new(Cancel::default());
        let stopper = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            stopper.cancel();
        });
        run(&mut ex, &cancel).await.unwrap();
        let p = progress.lock().unwrap();
        assert!(p.windows >= 2, "{} windows", p.windows);
        assert!(p.events >= 300, "{} events", p.events);
        let files = io.files.lock().unwrap();
        assert!(files.keys().filter(|k| k.starts_with("lake/sensors-")).count() >= 2, "{:?}", files.keys().collect::<Vec<_>>());
        assert!(p.outputs.len() >= 2 && p.outputs.iter().all(|o| o.node == "o"), "{:?}", p.outputs);
        assert_eq!(p.nodes["w"].status, "succeeded");
    }
}
