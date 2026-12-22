//! The STORAGE's monitor: the embedded Apache Ozone sampled every
//! second (Recon's REST API and the Ozone Manager's Prometheus counters),
//! the last hour kept in memory for the Playground's Storage dashboard.
//!
//! | Variable | | |
//! |---|---|---|
//! | `CUBE_STORAGE_RECON_URL` | | Recon (`http://127.0.0.1:9888`); unset, no monitor |
//! | `CUBE_STORAGE_OM_URL` | | the OM's HTTP address (`http://127.0.0.1:9874`), for the operation rates |
//! | `CUBE_STORAGE_MONITOR_SECONDS` | `1` | how often it samples (1-300) |

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use super::storage::FileStore;

pub const DEFAULT_SECONDS: u64 = 1;
/// The operation rates are taken over this span, so one request does not
/// read as a spike when sampling every second.
pub const RATE_SPAN: Duration = Duration::from_secs(10);
/// How much history is kept.
pub const WINDOW: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
pub struct MonitorConfig {
    pub recon: String,
    pub om: Option<String>,
    pub every: Duration,
    pub bucket: String,
}

impl MonitorConfig {
    /// `None` without `CUBE_STORAGE_RECON_URL`.
    pub fn from_env(bucket: &str) -> Option<Self> {
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().trim_end_matches('/').to_string())
                .filter(|v| !v.is_empty())
        };
        let seconds = var("CUBE_STORAGE_MONITOR_SECONDS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SECONDS)
            .clamp(1, 300);
        Some(Self {
            recon: var("CUBE_STORAGE_RECON_URL")?,
            om: var("CUBE_STORAGE_OM_URL"),
            every: Duration::from_secs(seconds),
            bucket: bucket.to_string(),
        })
    }
}

/// One sample. Counts are `None` when the source did not answer.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Milliseconds since the epoch.
    pub at: u64,
    /// Recon answered.
    pub up: bool,
    pub error: Option<String>,
    /// A listing through the S3 gateway, as the server sees it.
    pub s3_latency_ms: Option<f64>,
    pub s3_up: bool,
    pub datanodes: Option<u64>,
    pub healthy_datanodes: Option<u64>,
    pub pipelines: Option<u64>,
    pub containers: Option<u64>,
    pub open_containers: Option<u64>,
    pub missing_containers: Option<u64>,
    pub under_replicated: Option<u64>,
    pub capacity: Option<u64>,
    pub used: Option<u64>,
    pub remaining: Option<u64>,
    pub committed: Option<u64>,
    pub filesystem_capacity: Option<u64>,
    pub filesystem_used: Option<u64>,
    pub volumes: Option<u64>,
    pub buckets: Option<u64>,
    pub keys: Option<u64>,
    pub keys_pending_deletion: Option<u64>,
    pub open_keys: Option<u64>,
    /// The STORAGE bucket's bytes and files, as Recon last synced them.
    pub bucket_bytes: Option<u64>,
    pub bucket_keys: Option<u64>,
    /// Operations per minute since the previous sample (the OM's counters).
    pub writes_per_min: Option<f64>,
    pub reads_per_min: Option<f64>,
    pub deletes_per_min: Option<f64>,
    pub lists_per_min: Option<f64>,
    pub failures_per_min: Option<f64>,
}

/// The OM counters behind the rates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counters {
    pub writes: f64,
    pub reads: f64,
    pub deletes: f64,
    pub lists: f64,
    pub failures: f64,
}

/// The counters from the OM's `/prom` text.
pub fn counters_of(prom: &str) -> Counters {
    let mut c = Counters::default();
    for line in prom.lines() {
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let name = name.split('{').next().unwrap_or(name);
        let Some(metric) = name.strip_prefix("om_metrics_num_") else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        if metric.ends_with("_fails") {
            c.failures += value;
            continue;
        }
        match metric {
            "key_commits" => c.writes += value,
            "get_key_info" | "key_lookup" => c.reads += value,
            "key_deletes" => c.deletes += value,
            "key_lists" | "list_status" => c.lists += value,
            _ => {}
        }
    }
    c
}

/// Per minute between two readings `seconds` apart; a counter that went
/// back (the OM restarted) gives `None`.
fn rate(now: f64, before: f64, seconds: f64) -> Option<f64> {
    (now >= before && seconds > 0.0).then(|| (now - before) * 60.0 / seconds)
}

fn u(v: &Value, pointer: &str) -> Option<u64> {
    v.pointer(pointer).and_then(|x| x.as_u64().or_else(|| x.as_i64().map(|i| i.max(0) as u64)))
}

/// Fills `sample` from Recon's `clusterState`.
pub fn apply_cluster_state(sample: &mut Sample, state: &Value) {
    sample.datanodes = u(state, "/totalDatanodes");
    sample.healthy_datanodes = u(state, "/healthyDatanodes");
    sample.pipelines = u(state, "/pipelines");
    sample.containers = u(state, "/containers");
    sample.open_containers = u(state, "/openContainers");
    sample.missing_containers = u(state, "/missingContainers");
    sample.capacity = u(state, "/storageReport/capacity");
    sample.used = u(state, "/storageReport/used");
    sample.remaining = u(state, "/storageReport/remaining");
    sample.committed = u(state, "/storageReport/committed");
    sample.filesystem_capacity = u(state, "/storageReport/filesystemCapacity");
    sample.filesystem_used = u(state, "/storageReport/filesystemUsed");
    sample.volumes = u(state, "/volumes");
    sample.buckets = u(state, "/buckets");
    sample.keys = u(state, "/keys");
    sample.keys_pending_deletion = u(state, "/keysPendingDeletion");
}

#[derive(Debug, Default)]
struct State {
    samples: VecDeque<Sample>,
    /// Recon's datanodes, as last read.
    datanodes: Value,
    /// The OM counters of the last [`RATE_SPAN`], oldest first.
    counters: VecDeque<(Instant, Counters)>,
}

#[derive(Debug)]
pub struct Monitor {
    config: MonitorConfig,
    http: reqwest::Client,
    state: Mutex<State>,
}

impl Monitor {
    pub fn new(config: MonitorConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        Self { config, http, state: Mutex::new(State::default()) }
    }

    pub fn every(&self) -> Duration {
        self.config.every
    }

    async fn json(&self, path: &str) -> Result<Value, String> {
        let url = format!("{}{path}", self.config.recon);
        let response = self.http.get(&url).send().await.map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!("Recon {path}: {}", response.status()));
        }
        response.json().await.map_err(|e| format!("Recon {path}: {e}"))
    }

    async fn counters(&self) -> Option<Counters> {
        let om = self.config.om.as_ref()?;
        let response = self.http.get(format!("{om}/prom")).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        Some(counters_of(&response.text().await.ok()?))
    }

    /// Takes one sample and keeps it.
    pub async fn sample(&self, files: Option<&dyn FileStore>) -> Sample {
        let mut sample = Sample {
            at: chrono::Utc::now().timestamp_millis().max(0) as u64,
            ..Default::default()
        };
        let bucket = format!("/s3v/{}", self.config.bucket);
        let usage_path = format!("/api/v1/namespace/usage?path={bucket}");
        let summary_path = format!("/api/v1/namespace/summary?path={bucket}");
        let (state, unhealthy, open, usage, summary, datanodes, counters) = tokio::join!(
            self.json("/api/v1/clusterState"),
            self.json("/api/v1/containers/unhealthy"),
            self.json("/api/v1/keys/open/summary"),
            self.json(&usage_path),
            self.json(&summary_path),
            self.json("/api/v1/datanodes"),
            self.counters(),
        );
        match &state {
            Ok(state) => {
                sample.up = true;
                apply_cluster_state(&mut sample, state);
            }
            Err(e) => sample.error = Some(e.clone()),
        }
        if let Ok(v) = &unhealthy {
            sample.under_replicated = u(v, "/underReplicatedCount");
        }
        if let Ok(v) = &open {
            sample.open_keys = u(v, "/totalOpenKeys");
        }
        if let Ok(v) = &usage {
            sample.bucket_bytes = u(v, "/size");
        }
        if let Ok(v) = &summary {
            sample.bucket_keys = u(v, "/countStats/numKey");
        }
        if let Some(files) = files {
            let started = Instant::now();
            sample.s3_up = files.any_under("__monitor__/").await.is_ok();
            sample.s3_latency_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
        }

        let mut kept = self.state.lock().unwrap();
        if let Some(now) = counters {
            let taken = Instant::now();
            while kept.counters.len() > 1
                && kept.counters.front().is_some_and(|(t, _)| taken.duration_since(*t) > RATE_SPAN)
            {
                kept.counters.pop_front();
            }
            if let Some(&(then, before)) = kept.counters.front() {
                let seconds = taken.duration_since(then).as_secs_f64();
                sample.writes_per_min = rate(now.writes, before.writes, seconds);
                sample.reads_per_min = rate(now.reads, before.reads, seconds);
                sample.deletes_per_min = rate(now.deletes, before.deletes, seconds);
                sample.lists_per_min = rate(now.lists, before.lists, seconds);
                sample.failures_per_min = rate(now.failures, before.failures, seconds);
            }
            kept.counters.push_back((taken, now));
        }
        if let Ok(v) = datanodes {
            kept.datanodes = v.get("datanodes").cloned().unwrap_or(Value::Null);
        }
        let oldest = sample.at.saturating_sub(WINDOW.as_millis() as u64);
        while kept.samples.front().is_some_and(|s| s.at < oldest) {
            kept.samples.pop_front();
        }
        kept.samples.push_back(sample.clone());
        sample
    }

    /// The samples taken after `since` (all of them without it), and the
    /// datanodes as last read.
    pub fn snapshot(&self, since: Option<u64>) -> (Vec<Sample>, Value) {
        let kept = self.state.lock().unwrap();
        let samples = kept
            .samples
            .iter()
            .filter(|s| since.is_none_or(|t| s.at > t))
            .cloned()
            .collect();
        (samples, kept.datanodes.clone())
    }

    /// Samples forever, every [`Monitor::every`].
    pub async fn run(self: Arc<Self>, files: Option<Arc<dyn FileStore>>) {
        let mut tick = tokio::time::interval(self.config.every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let sample = self.sample(files.as_deref()).await;
            if let Some(e) = &sample.error {
                tracing::debug!("storage monitor: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_add_the_om_metrics() {
        let prom = "# TYPE x gauge\n\
            om_metrics_num_key_commits{context=\"dfs\",hostname=\"h\"} 5\n\
            om_metrics_num_get_key_info{context=\"dfs\"} 3\n\
            om_metrics_num_key_lookup{context=\"dfs\"} 2\n\
            om_metrics_num_key_deletes{context=\"dfs\"} 1\n\
            om_metrics_num_key_lists{context=\"dfs\"} 4\n\
            om_metrics_num_key_commit_fails{context=\"dfs\"} 2\n\
            om_metrics_num_get_acl{context=\"dfs\"} 9\n";
        assert_eq!(
            counters_of(prom),
            Counters { writes: 5.0, reads: 5.0, deletes: 1.0, lists: 4.0, failures: 2.0 }
        );
        assert_eq!(rate(10.0, 4.0, 30.0), Some(12.0));
        assert_eq!(rate(1.0, 4.0, 30.0), None);
    }

    #[test]
    fn cluster_state_fills_the_sample() {
        let state = serde_json::json!({
            "pipelines": 1, "totalDatanodes": 2, "healthyDatanodes": 1,
            "storageReport": {"capacity": 100, "used": 10, "remaining": 80, "committed": 5,
                              "filesystemCapacity": 200, "filesystemUsed": 150},
            "containers": 3, "missingContainers": 0, "openContainers": 1,
            "volumes": 1, "buckets": 2, "keys": 7, "keysPendingDeletion": 0
        });
        let mut s = Sample::default();
        apply_cluster_state(&mut s, &state);
        assert_eq!((s.datanodes, s.healthy_datanodes, s.keys), (Some(2), Some(1), Some(7)));
        assert_eq!((s.capacity, s.used, s.filesystem_used), (Some(100), Some(10), Some(150)));
    }

    #[tokio::test]
    async fn an_unreachable_recon_is_a_down_sample_kept_in_history() {
        let monitor = Monitor::new(MonitorConfig {
            recon: "http://127.0.0.1:9".into(),
            om: None,
            every: Duration::from_secs(15),
            bucket: "b".into(),
        });
        let s = monitor.sample(None).await;
        assert!(!s.up);
        assert!(s.error.is_some());
        let (all, _) = monitor.snapshot(None);
        assert_eq!(all.len(), 1);
        assert!(monitor.snapshot(Some(s.at)).0.is_empty());
    }
}
