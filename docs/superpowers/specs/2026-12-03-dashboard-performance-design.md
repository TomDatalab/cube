# Dashboard: server performance viewer — design (short)

**Intent.** The Playground's first sidebar item, "Dashboard", shows how the
cube-rust server is performing right now and over the last hour, so an admin
can see load, latency, errors and resource use without SSH (SSH is closed on
siad-dev).

**Goals.** A collector inside the server; one admin route that returns the
history; a page with recharts charts (the patterns from
recharts.github.io/en-US/examples: stacked areas, lines, bars, tooltips).
**Non-goals.** Long-term history, alerting, per-tenant breakdowns.
**Anti-goals.** New services on the VM; the page's own polling inflating the
numbers it shows.

**Approaches.** (1) In-process collector + `/cube-system/v1/metrics` —
**chosen by the user**: no new infrastructure; history resets on restart.
(2) Prometheus exporter + Prometheus on the VM: durable history, one more
service in the pipeline. (3) Browser-only timing of `/readyz`: no CPU, memory
or errors.

**Decided (user).** Option 1; Dashboard is the first sidebar item; recharts.

**Calls I made.**
- Admins only: the route sits behind `platform_admin_only`; the sidebar item
  and the route are admin-only. It exposes host data.
- One sample every 5 s, 720 kept (1 h) in a ring buffer in memory.
- Per request (tower middleware over the whole router): status class
  (2xx/3xx/4xx/5xx), latency, in-flight count, and the route's matched path
  (unmatched paths = `static`). The metrics route itself is not counted.
- Per sample: requests/s, counts by class, p50/p95/p99/max latency,
  in-flight; process CPU %, RSS, threads, open files; host CPU %, memory
  used/total, load 1/5/15, disk used/total of `/`. Read from `/proc` and
  `statvfs` (Linux; elsewhere those fields are null).
- Slowest routes over the window: count, average, max, 5xx count, top 8.
- Page: window selector 5 min / 15 min / 1 h; KPI cards (req/s, p95, 5xx %,
  CPU, memory, uptime); charts: requests/s stacked by class, latency
  p50/p95/p99, CPU process × host, memory, load average, slowest routes
  (bars), resources (threads, open files, disk). Polls every 5 s.

**Left to the builder.** Layout details, colors from the existing chart
palette, wording.
