//! The server's own performance numbers, for the Playground's Dashboard.
//!
//! Requests are recorded as they finish ([`Metrics::record`]); every
//! [`SAMPLE_INTERVAL`] the sampler closes the interval into a [`Sample`],
//! adding what the system says about the process and the host (Linux
//! `/proc` and `statvfs`; `None` elsewhere). The last [`CAPACITY`] samples
//! (one hour) are kept in memory and served by `/cube-system/v1/metrics`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// One sample a second: the Server Monitor is live.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// One hour of samples.
pub const CAPACITY: usize = 3600;
/// Latencies kept per interval; past it, new ones replace old ones in turn.
const LATENCY_CAP: usize = 4096;
const TOP_ROUTES: usize = 8;

#[derive(Default)]
struct RouteInterval {
    count: u64,
    total_ms: f64,
    max_ms: f64,
    errors: u64,
}

#[derive(Default)]
struct Interval {
    // 2xx (1xx counted here), 3xx, 4xx, 5xx
    classes: [u64; 4],
    latencies: Vec<f64>,
    seen: u64,
    routes: HashMap<String, RouteInterval>,
}

/// What the system says at sampling time; every field may be unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemReading {
    pub proc_cpu: Option<f64>,
    pub host_cpu: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub threads: Option<u64>,
    pub open_files: Option<u64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub load: Option<[f64; 3]>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    /// Busy % of each core, in `/proc/stat` order.
    pub cores: Option<Vec<f64>>,
    pub net: Option<NetRates>,
}

/// What the network interfaces (all but loopback) moved per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetRates {
    pub rx_bytes: f64,
    pub tx_bytes: f64,
    pub rx_packets: f64,
    pub tx_packets: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Milliseconds since the Unix epoch.
    pub ts: u64,
    pub rps: f64,
    pub s2xx: u64,
    pub s3xx: u64,
    pub s4xx: u64,
    pub s5xx: u64,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
    pub max: Option<f64>,
    pub in_flight: i64,
    pub proc_cpu: Option<f64>,
    pub host_cpu: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
    pub threads: Option<u64>,
    pub open_files: Option<u64>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    pub cores: Option<Vec<f64>>,
    /// Bytes and packets per second, received and sent.
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    pub net_rx_pps: Option<f64>,
    pub net_tx_pps: Option<f64>,
    /// Requests in the interval by route.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub requests: BTreeMap<String, u64>,
    #[serde(skip)]
    routes: Vec<(String, u64, f64, f64, u64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteStat {
    pub route: String,
    pub count: u64,
    pub avg_ms: f64,
    pub max_ms: f64,
    pub errors: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSnapshot {
    pub started_at: u64,
    pub uptime_seconds: u64,
    pub interval_seconds: u64,
    pub samples: Vec<Sample>,
    /// The slowest routes by average over the kept samples.
    pub routes: Vec<RouteStat>,
}

pub struct Metrics {
    capacity: usize,
    started: Instant,
    started_at: SystemTime,
    in_flight: AtomicI64,
    current: Mutex<(Interval, Instant)>,
    samples: Mutex<VecDeque<Sample>>,
}

fn epoch_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Nearest-rank percentile of sorted values.
fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

impl Metrics {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            started: Instant::now(),
            started_at: SystemTime::now(),
            in_flight: AtomicI64::new(0),
            current: Mutex::new((Interval::default(), Instant::now())),
            samples: Mutex::new(VecDeque::with_capacity(capacity)),
        }
    }

    pub fn begin(&self) {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
    }

    pub fn end(&self) {
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn record(&self, route: &str, status: u16, elapsed: Duration) {
        let ms = elapsed.as_secs_f64() * 1000.0;
        let mut guard = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let interval = &mut guard.0;
        let class = match status {
            300..=399 => 1,
            400..=499 => 2,
            500..=599 => 3,
            _ => 0,
        };
        interval.classes[class] += 1;
        if interval.latencies.len() < LATENCY_CAP {
            interval.latencies.push(ms);
        } else {
            let slot = (interval.seen as usize) % LATENCY_CAP;
            interval.latencies[slot] = ms;
        }
        interval.seen += 1;
        let r = interval.routes.entry(route.to_string()).or_default();
        r.count += 1;
        r.total_ms += ms;
        r.max_ms = r.max_ms.max(ms);
        if status >= 500 {
            r.errors += 1;
        }
    }

    /// Closes the current interval into a sample taken at `now`.
    pub fn sample(&self, now: SystemTime, system: SystemReading) {
        let (interval, elapsed) = {
            let mut guard = self.current.lock().unwrap_or_else(|e| e.into_inner());
            let elapsed = guard.1.elapsed();
            let interval = std::mem::take(&mut guard.0);
            guard.1 = Instant::now();
            (interval, elapsed)
        };
        let mut sorted = interval.latencies;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let total: u64 = interval.classes.iter().sum();
        let secs = elapsed.as_secs_f64().max(1e-3);
        let load = system.load;
        let net = system.net;
        let requests = interval.routes.iter().map(|(k, r)| (k.clone(), r.count)).collect();
        let sample = Sample {
            ts: epoch_ms(now),
            rps: total as f64 / secs,
            s2xx: interval.classes[0],
            s3xx: interval.classes[1],
            s4xx: interval.classes[2],
            s5xx: interval.classes[3],
            p50: percentile(&sorted, 50.0),
            p95: percentile(&sorted, 95.0),
            p99: percentile(&sorted, 99.0),
            max: sorted.last().copied(),
            in_flight: self.in_flight.load(Ordering::Relaxed),
            proc_cpu: system.proc_cpu,
            host_cpu: system.host_cpu,
            rss_bytes: system.rss_bytes,
            mem_used: system.mem_used,
            mem_total: system.mem_total,
            load1: load.map(|l| l[0]),
            load5: load.map(|l| l[1]),
            load15: load.map(|l| l[2]),
            threads: system.threads,
            open_files: system.open_files,
            disk_used: system.disk_used,
            disk_total: system.disk_total,
            cores: system.cores,
            net_rx_bps: net.map(|n| n.rx_bytes),
            net_tx_bps: net.map(|n| n.tx_bytes),
            net_rx_pps: net.map(|n| n.rx_packets),
            net_tx_pps: net.map(|n| n.tx_packets),
            requests,
            routes: interval
                .routes
                .into_iter()
                .map(|(k, r)| (k, r.count, r.total_ms, r.max_ms, r.errors))
                .collect(),
        };
        let mut samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        while samples.len() >= self.capacity.max(1) {
            samples.pop_front();
        }
        samples.push_back(sample);
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        self.snapshot_since(None)
    }

    /// The samples taken after `since` (ms since the epoch), all without it;
    /// the routes always cover every kept sample.
    pub fn snapshot_since(&self, since: Option<u64>) -> MetricsSnapshot {
        let kept = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let mut by_route: HashMap<&str, (u64, f64, f64, u64)> = HashMap::new();
        for s in kept.iter() {
            for (route, count, total, max, errors) in &s.routes {
                let e = by_route.entry(route.as_str()).or_default();
                e.0 += count;
                e.1 += total;
                e.2 = e.2.max(*max);
                e.3 += errors;
            }
        }
        let mut routes: Vec<RouteStat> = by_route
            .into_iter()
            .filter(|(_, v)| v.0 > 0)
            .map(|(route, (count, total, max, errors))| RouteStat {
                route: route.to_string(),
                count,
                avg_ms: total / count as f64,
                max_ms: max,
                errors,
            })
            .collect();
        routes.sort_by(|a, b| b.avg_ms.total_cmp(&a.avg_ms).then(a.route.cmp(&b.route)));
        routes.truncate(TOP_ROUTES);
        let samples: Vec<Sample> = kept
            .iter()
            .filter(|s| since.is_none_or(|t| s.ts > t))
            .cloned()
            .collect();
        drop(kept);
        MetricsSnapshot {
            started_at: epoch_ms(self.started_at),
            uptime_seconds: self.started.elapsed().as_secs(),
            interval_seconds: SAMPLE_INTERVAL.as_secs(),
            samples,
            routes,
        }
    }
}

/// The process-wide collector.
pub fn global() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| Metrics::new(CAPACITY))
}

// ---- Reading the system (Linux) ----

/// CPU counters from the previous reading, to turn totals into percentages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CpuTicks {
    pub process: u64,
    pub busy: u64,
    pub total: u64,
}

/// utime + stime of `/proc/self/stat`. The command name may hold spaces and
/// parentheses, so fields are counted after the last `)`.
pub fn parse_self_stat(text: &str) -> Option<u64> {
    let rest = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] is field 3 (state); utime is field 14, stime 15.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// VmRSS (bytes) and Threads of `/proc/self/status`.
pub fn parse_status(text: &str) -> (Option<u64>, Option<u64>) {
    let mut rss = None;
    let mut threads = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("VmRSS:") {
            rss = v.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).map(|kb| kb * 1024);
        } else if let Some(v) = line.strip_prefix("Threads:") {
            threads = v.trim().parse().ok();
        }
    }
    (rss, threads)
}

/// (busy, total) ticks of the aggregate `cpu` line of `/proc/stat`; idle and
/// iowait are not busy.
pub fn parse_proc_stat_cpu(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|v| v.parse().ok())
        .collect::<Option<_>>()?;
    if values.len() < 4 {
        return None;
    }
    let total: u64 = values.iter().take(8).sum();
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// (busy, total) ticks of each `cpuN` line of `/proc/stat`, in order.
pub fn parse_proc_stat_cores(text: &str) -> Vec<(u64, u64)> {
    text.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .filter_map(|line| {
            let values: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .map(|v| v.parse().ok())
                .collect::<Option<_>>()?;
            if values.len() < 4 {
                return None;
            }
            let total: u64 = values.iter().take(8).sum();
            let idle = values[3] + values.get(4).copied().unwrap_or(0);
            Some((total - idle, total))
        })
        .collect()
}

/// Busy % of each core since `prev`; `None` without a reading of as many cores.
pub fn core_percents(prev: &[(u64, u64)], now: &[(u64, u64)]) -> Option<Vec<f64>> {
    if prev.is_empty() || prev.len() != now.len() {
        return None;
    }
    Some(
        prev.iter()
            .zip(now)
            .map(|(p, n)| {
                let total = n.1.saturating_sub(p.1);
                if total == 0 {
                    0.0
                } else {
                    n.0.saturating_sub(p.0) as f64 / total as f64 * 100.0
                }
            })
            .collect(),
    )
}

/// Totals of `/proc/net/dev` over every interface but loopback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NetCounters {
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
}

pub fn parse_net_dev(text: &str) -> Option<NetCounters> {
    let mut sum = NetCounters::default();
    let mut any = false;
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else { continue };
        if name.trim() == "lo" {
            continue;
        }
        let v: Vec<u64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        if v.len() < 10 {
            continue;
        }
        sum.rx_bytes += v[0];
        sum.rx_packets += v[1];
        sum.tx_bytes += v[8];
        sum.tx_packets += v[9];
        any = true;
    }
    any.then_some(sum)
}

/// Per second between two readings `secs` apart; `None` without a previous one.
pub fn net_rates(prev: Option<NetCounters>, now: NetCounters, secs: f64) -> Option<NetRates> {
    let prev = prev?;
    if secs <= 0.0 {
        return None;
    }
    let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
    Some(NetRates {
        rx_bytes: rate(prev.rx_bytes, now.rx_bytes),
        tx_bytes: rate(prev.tx_bytes, now.tx_bytes),
        rx_packets: rate(prev.rx_packets, now.rx_packets),
        tx_packets: rate(prev.tx_packets, now.tx_packets),
    })
}

/// The counters of the previous reading, to turn totals into rates.
#[derive(Clone, Debug, Default)]
pub struct Previous {
    pub cpu: Option<CpuTicks>,
    pub cores: Vec<(u64, u64)>,
    pub net: Option<(NetCounters, Instant)>,
}

/// MemTotal and MemAvailable of `/proc/meminfo`, in bytes.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

pub fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut it = text.split_whitespace().map(|v| v.parse::<f64>().ok());
    Some([it.next()??, it.next()??, it.next()??])
}

/// Percentages of the whole machine since `prev`; `None` without one.
pub fn cpu_percent(prev: Option<CpuTicks>, now: CpuTicks) -> (Option<f64>, Option<f64>) {
    let Some(prev) = prev else {
        return (None, None);
    };
    let total = now.total.saturating_sub(prev.total);
    if total == 0 {
        return (None, None);
    }
    let process = now.process.saturating_sub(prev.process) as f64 / total as f64 * 100.0;
    let host = now.busy.saturating_sub(prev.busy) as f64 / total as f64 * 100.0;
    (Some(process), Some(host))
}

#[cfg(unix)]
fn disk(path: &str) -> (Option<u64>, Option<u64>) {
    let Ok(c_path) = std::ffi::CString::new(path) else {
        return (None, None);
    };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid NUL-terminated path and a zeroed out-struct.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block = stat.f_frsize as u64;
    let total = stat.f_blocks as u64 * block;
    let used = (stat.f_blocks as u64).saturating_sub(stat.f_bfree as u64) * block;
    (Some(used), Some(total))
}

#[cfg(not(unix))]
fn disk(_path: &str) -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// Reads the system now; `prev` carries the counters between calls.
pub fn read_system(prev: &mut Previous) -> SystemReading {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let process = read("/proc/self/stat").as_deref().and_then(parse_self_stat);
    let stat = read("/proc/stat");
    let host = stat.as_deref().and_then(parse_proc_stat_cpu);
    let (proc_cpu, host_cpu) = match (process, host) {
        (Some(process), Some((busy, total))) => {
            let now = CpuTicks { process, busy, total };
            let pct = cpu_percent(prev.cpu, now);
            prev.cpu = Some(now);
            pct
        }
        _ => (None, None),
    };
    let cores_now = stat.as_deref().map(parse_proc_stat_cores).unwrap_or_default();
    let cores = core_percents(&prev.cores, &cores_now);
    prev.cores = cores_now;
    let net = read("/proc/net/dev").as_deref().and_then(parse_net_dev).and_then(|now| {
        let at = Instant::now();
        let rates = prev
            .net
            .and_then(|(before, then)| net_rates(Some(before), now, at.duration_since(then).as_secs_f64()));
        prev.net = Some((now, at));
        rates
    });
    let (rss_bytes, threads) = read("/proc/self/status")
        .as_deref()
        .map(parse_status)
        .unwrap_or((None, None));
    let (mem_total, mem_available) = read("/proc/meminfo")
        .as_deref()
        .map(parse_meminfo)
        .unwrap_or((None, None));
    let open_files = std::fs::read_dir("/proc/self/fd").ok().map(|d| d.count() as u64);
    let (disk_used, disk_total) = disk("/");
    SystemReading {
        proc_cpu,
        host_cpu,
        rss_bytes,
        threads,
        open_files,
        mem_used: mem_total.zip(mem_available).map(|(t, a)| t.saturating_sub(a)),
        mem_total,
        load: read("/proc/loadavg").as_deref().and_then(parse_loadavg),
        disk_used,
        disk_total,
        cores,
        net,
    }
}

/// Samples the global collector every [`SAMPLE_INTERVAL`], forever.
pub async fn run_sampler() {
    let mut prev = Previous::default();
    // The first reading only sets the baselines.
    let _ = read_system(&mut prev);
    let mut tick = tokio::time::interval(SAMPLE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    loop {
        tick.tick().await;
        let mut p = std::mem::take(&mut prev);
        let reading = tokio::task::spawn_blocking(move || {
            let r = read_system(&mut p);
            (r, p)
        })
        .await;
        if let Ok((reading, p)) = reading {
            prev = p;
            global().sample(SystemTime::now(), reading);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn percentiles_from_recorded_latencies() {
        let m = Metrics::new(10);
        for n in 1..=100 {
            m.record("/a", 200, ms(n));
        }
        m.sample(SystemTime::now(), SystemReading::default());
        let s = &m.snapshot().samples[0];
        assert_eq!(s.p50, Some(50.0));
        assert_eq!(s.p95, Some(95.0));
        assert_eq!(s.p99, Some(99.0));
        assert_eq!(s.max, Some(100.0));
        assert_eq!(s.s2xx, 100);
        assert!(s.rps > 0.0);
    }

    #[test]
    fn status_classes_counted() {
        let m = Metrics::new(10);
        m.record("/a", 200, ms(1));
        m.record("/a", 302, ms(1));
        m.record("/a", 404, ms(1));
        m.record("/a", 500, ms(1));
        m.sample(SystemTime::now(), SystemReading::default());
        let s = &m.snapshot().samples[0];
        assert_eq!((s.s2xx, s.s3xx, s.s4xx, s.s5xx), (1, 1, 1, 1));
    }

    #[test]
    fn empty_interval_has_no_percentiles() {
        let m = Metrics::new(10);
        m.sample(SystemTime::now(), SystemReading::default());
        let s = &m.snapshot().samples[0];
        assert_eq!(s.rps, 0.0);
        assert_eq!((s.p50, s.p95, s.p99, s.max), (None, None, None, None));
    }

    #[test]
    fn ring_buffer_keeps_capacity() {
        let m = Metrics::new(3);
        for i in 0..5u64 {
            m.sample(UNIX_EPOCH + Duration::from_secs(i), SystemReading::default());
        }
        let ts: Vec<u64> = m.snapshot().samples.iter().map(|s| s.ts).collect();
        assert_eq!(ts, vec![2000, 3000, 4000]);
    }

    #[test]
    fn slowest_routes_top_8_by_average() {
        let m = Metrics::new(10);
        for i in 1..=10u64 {
            m.record(&format!("/r{i}"), 200, ms(i * 10));
        }
        m.record("/r10", 503, ms(10));
        m.sample(SystemTime::now(), SystemReading::default());
        let routes = m.snapshot().routes;
        assert_eq!(routes.len(), 8);
        assert_eq!(routes[0].route, "/r9");
        assert_eq!(routes[1].route, "/r8");
        let r10 = m.snapshot().routes.into_iter().find(|r| r.route == "/r10");
        // /r10 averages 55 ms, below /r6's 60.
        assert!(r10.is_some());
        let r10 = r10.unwrap();
        assert_eq!((r10.count, r10.errors, r10.max_ms), (2, 1, 100.0));
    }

    #[test]
    fn since_hands_out_only_newer_samples() {
        let m = Metrics::new(10);
        m.record("/a", 200, ms(5));
        for i in 1..=3u64 {
            m.sample(UNIX_EPOCH + Duration::from_secs(i), SystemReading::default());
        }
        let ts: Vec<u64> = m.snapshot_since(Some(2000)).samples.iter().map(|s| s.ts).collect();
        assert_eq!(ts, vec![3000]);
        assert_eq!(m.snapshot_since(Some(3000)).samples.len(), 0);
        // The routes still cover the whole hour.
        assert_eq!(m.snapshot_since(Some(3000)).routes.len(), 1);
        assert_eq!(m.snapshot().samples.len(), 3);
    }

    #[test]
    fn in_flight_is_sampled() {
        let m = Metrics::new(10);
        m.begin();
        m.begin();
        m.end();
        m.sample(SystemTime::now(), SystemReading::default());
        assert_eq!(m.snapshot().samples[0].in_flight, 1);
    }

    #[test]
    fn cpu_percent_needs_two_readings() {
        let now = CpuTicks { process: 50, busy: 300, total: 1000 };
        assert_eq!(cpu_percent(None, now), (None, None));
        let prev = CpuTicks { process: 0, busy: 100, total: 0 };
        assert_eq!(cpu_percent(Some(prev), now), (Some(5.0), Some(20.0)));
        assert_eq!(cpu_percent(Some(now), now), (None, None));
    }

    #[test]
    fn parses_self_stat_with_odd_names() {
        let text = "1234 (cube (server) x) S 1 2 3 4 5 6 7 8 9 10 111 222 0 0 20 0";
        assert_eq!(parse_self_stat(text), Some(333));
        assert_eq!(parse_self_stat("1234 (x) S 1 2"), None);
        assert_eq!(parse_self_stat("garbage"), None);
    }

    #[test]
    fn parses_status() {
        let text = "Name:\tcube\nVmRSS:\t  2048 kB\nThreads:\t17\n";
        assert_eq!(parse_status(text), (Some(2048 * 1024), Some(17)));
        assert_eq!(parse_status("Name:\tx\n"), (None, None));
    }

    #[test]
    fn parses_proc_stat_cpu() {
        let text = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(parse_proc_stat_cpu(text), Some((150, 1000)));
        assert_eq!(parse_proc_stat_cpu("intr 1 2 3\n"), None);
    }

    #[test]
    fn parses_meminfo_and_loadavg() {
        let text = "MemTotal:       1000 kB\nMemFree: 1 kB\nMemAvailable:    400 kB\n";
        assert_eq!(parse_meminfo(text), (Some(1_024_000), Some(409_600)));
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), (Some(1024), None));
        assert_eq!(parse_loadavg("0.50 1.25 2.00 1/200 999"), Some([0.5, 1.25, 2.0]));
        assert_eq!(parse_loadavg("0.5"), None);
    }

    #[test]
    fn parses_each_core_and_its_share() {
        let text = "cpu  10 0 10 80 0 0 0 0\ncpu0 5 0 5 40 0 0 0 0\ncpu1 5 0 5 40 0 0 0 0\nintr 1\n";
        assert_eq!(parse_proc_stat_cores(text), vec![(10, 50), (10, 50)]);
        let later = [(60, 100), (10, 100)];
        assert_eq!(core_percents(&[(10, 50), (10, 50)], &later), Some(vec![100.0, 0.0]));
        assert_eq!(core_percents(&[], &later), None);
        assert_eq!(core_percents(&[(1, 1)], &later), None);
    }

    #[test]
    fn parses_net_dev_without_loopback() {
        let text = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets\n    lo: 999 9 0 0 0 0 0 0 999 9 0 0 0 0 0 0\n  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n  eth1: 24 2 0 0 0 0 0 0 4 1 0 0 0 0 0 0\n";
        let now = parse_net_dev(text).unwrap();
        assert_eq!(now, NetCounters { rx_bytes: 1024, rx_packets: 12, tx_bytes: 504, tx_packets: 6 });
        assert_eq!(parse_net_dev("Inter-|\n face |\n"), None);
        let before = NetCounters { rx_bytes: 24, rx_packets: 2, tx_bytes: 4, tx_packets: 0 };
        let rates = net_rates(Some(before), now, 2.0).unwrap();
        assert_eq!((rates.rx_bytes, rates.tx_bytes, rates.rx_packets, rates.tx_packets), (500.0, 250.0, 5.0, 3.0));
        assert_eq!(net_rates(None, now, 1.0), None);
    }

    #[test]
    fn requests_by_route_in_each_sample() {
        let m = Metrics::new(10);
        m.record("/cube/v1/load", 200, ms(1));
        m.record("/cube/v1/load", 500, ms(1));
        m.record("/cube/v1/meta", 200, ms(1));
        m.sample(SystemTime::now(), SystemReading {
            cores: Some(vec![10.0, 20.0]),
            net: Some(NetRates { rx_bytes: 1.0, tx_bytes: 2.0, rx_packets: 3.0, tx_packets: 4.0 }),
            ..Default::default()
        });
        m.sample(SystemTime::now(), SystemReading::default());
        let v = serde_json::to_value(m.snapshot()).unwrap();
        assert_eq!(v["samples"][0]["requests"], serde_json::json!({ "/cube/v1/load": 2, "/cube/v1/meta": 1 }));
        assert_eq!(v["samples"][0]["cores"], serde_json::json!([10.0, 20.0]));
        assert_eq!((v["samples"][0]["netRxBps"].clone(), v["samples"][0]["netTxPps"].clone()), (serde_json::json!(1.0), serde_json::json!(4.0)));
        // An interval without requests leaves the map out.
        assert!(v["samples"][1].get("requests").is_none());
        assert!(v["samples"][1]["cores"].is_null());
    }

    #[test]
    fn snapshot_serializes_camel_case() {
        let m = Metrics::new(2);
        m.sample(SystemTime::now(), SystemReading { load: Some([1.0, 2.0, 3.0]), ..Default::default() });
        let v = serde_json::to_value(m.snapshot()).unwrap();
        assert_eq!(v["intervalSeconds"], 1);
        assert_eq!(v["samples"][0]["load5"], 2.0);
        assert!(v["samples"][0]["procCpu"].is_null());
        assert!(v["samples"][0].get("routes").is_none());
    }
}
