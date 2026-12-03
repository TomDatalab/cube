# Dashboard performance viewer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An admin-only Dashboard page, first in the sidebar, charting the server's performance over the last hour.

**Architecture:** A process-wide collector in `cubeserver` (middleware + 5 s sampler over `/proc`) keeps 720 samples in a ring buffer and serves them at `GET /cube-system/v1/metrics`; the Playground polls it every 5 s and draws recharts charts.

**Tech Stack:** Rust (axum 0.7, tokio, libc for `statvfs`), React + recharts 2.12.7, vitest.

**Spec:** `docs/superpowers/specs/2026-12-03-dashboard-performance-design.md`

## Global Constraints

- Sample every 5 s; keep 720 samples (1 h).
- Route `GET /cube-system/v1/metrics`, behind `auth_middleware` + `platform_admin_only`; not counted in its own metrics.
- Unmatched paths are labelled `static`. Slowest routes: top 8 by average.
- Linux-only fields (`/proc`, `statvfs`) are `null` elsewhere or on read failure.
- Dashboard is the first sidebar item and `admin: true`; route wrapped in `AdminOnly`.
- Windows 5 / 15 / 60 minutes; poll every 5 s.
- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo … -j 4`; never `cargo fmt` the workspace.
- No Claude attribution in commits.

## Review Focus

- First sample before any CPU delta exists: CPU fields `null`, not 0 or NaN (Task 1 test `cpu_percent_needs_two_readings`).
- A window with zero requests: percentiles `null`, rps 0 (Task 1 test `empty_interval_has_no_percentiles`).
- `/proc` text with missing keys: parsers return `None`, never panic (Task 1 parser tests).
- Fetch failure or 403 on the page: an error message, charts keep the last data (Task 3 test `shows the error`).
- Null fields in samples: KPIs show "—" (Task 3 test `formats missing values`).

---

### Task 1: Collector (`cubeserver/src/metrics.rs`)

**Files:** Create `rust/cube/cubeserver/src/metrics.rs`; modify `src/lib.rs` (`pub mod metrics;`), `Cargo.toml` (`libc = "0.2"`).

**Interfaces — Produces:**
- `pub struct Metrics` with `pub fn new(capacity: usize) -> Self`, `pub fn record(&self, route: &str, status: u16, elapsed: Duration)`, `pub fn begin()/end()` for in-flight, `pub fn sample(&self, now: SystemTime, system: SystemReading)`, `pub fn snapshot(&self) -> MetricsSnapshot`.
- `pub fn global() -> &'static Metrics` (capacity 720).
- `pub struct SystemReading` (all `Option`) and `pub fn read_system(prev: &mut Option<CpuTicks>) -> SystemReading`.
- Parsers: `parse_self_stat(&str) -> Option<u64>` (utime+stime), `parse_status(&str) -> (Option<u64> rss_bytes, Option<u64> threads)`, `parse_proc_stat_cpu(&str) -> Option<(u64 busy, u64 total)>`, `parse_meminfo(&str) -> (Option<u64> total, Option<u64> available)` in bytes, `parse_loadavg(&str) -> Option<[f64; 3]>`.
- JSON (camelCase): `{ startedAt, uptimeSeconds, intervalSeconds: 5, samples: [{ ts, rps, s2xx, s3xx, s4xx, s5xx, p50, p95, p99, max, inFlight, procCpu, hostCpu, rssBytes, memUsed, memTotal, load1, load5, load15, threads, openFiles, diskUsed, diskTotal }], routes: [{ route, count, avgMs, maxMs, errors }] }`.

- [ ] Tests: `percentiles_from_recorded_latencies` (100 records 1..=100 ms → p50 50, p95 95, p99 99, max 100); `status_classes_counted` (200, 404, 500 → 1 each); `empty_interval_has_no_percentiles`; `ring_buffer_keeps_capacity` (capacity 3, 5 samples → 3, oldest dropped); `slowest_routes_top_8_by_average`; `cpu_percent_needs_two_readings`; parser tests on fixed `/proc` strings, including a missing-key case.
- [ ] Implement; run `cargo test -p cubeserver --lib metrics -j 4`; commit.

### Task 2: Middleware, sampler, route

**Files:** Create `src/handlers/metrics.rs`; modify `src/handlers/mod.rs`, `src/app.rs` (route in `admin_only`, `from_fn` layer outermost in `build_app`), `src/main.rs` (spawn the 5 s sampler).

- [ ] Middleware records `MatchedPath` or `static`, skips `/cube-system/v1/metrics`.
- [ ] Test (tests/api.rs style): GET `/cube-system/v1/metrics` returns 200 with `intervalSeconds` 5 and `samples` array; a prior `/readyz` request is counted after a forced `sample`.
- [ ] Build release; commit.

### Task 3: Dashboard page

**Files:** Create `src/pages/Dashboard/metrics.ts` (types, `windowSamples(samples, minutes, nowMs)`, `formatBytes`, `formatMs`, `formatPercent`, `formatUptime`; null → "—"), rewrite `DashboardPage.tsx`; modify `Sidebar.tsx` (Dashboard first, `admin: true`), `index.tsx` (`AdminOnly`), tests.

- [ ] Tests: helpers; page renders KPI titles from a mocked fetch; `shows the error` on 403; sidebar order `['Dashboard', 'Playground', …]` for admins, absent for plain users.
- [ ] Charts: AreaChart stacked (2xx/3xx/4xx/5xx), LineChart p50/p95/p99, LineChart CPU process/host, AreaChart memory, LineChart load, horizontal BarChart slowest routes, resources table/cards. `ResponsiveContainer`, `Tooltip`, `Legend`, colors from `CHART_SOLID_COLORS`.
- [ ] vitest + tsc; build; install locally; commit.
