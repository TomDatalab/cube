// The server's performance numbers (`/cube-system/v1/metrics`) and how the
// Dashboard shows them.

export const METRICS_PATH = '/cube-system/v1/metrics';
// Live: the server samples every second and the page asks every second, for
// the samples it has not seen (`?since=`).
export const POLL_MS = 1000;
export const KEEP_MS = 60 * 60 * 1000;
// The first one is the default: the last minute, second by second.
export const WINDOWS = [1, 5, 15, 60] as const;
export type WindowMinutes = (typeof WINDOWS)[number];

export type Sample = {
  ts: number;
  rps: number;
  s2xx: number;
  s3xx: number;
  s4xx: number;
  s5xx: number;
  p50: number | null;
  p95: number | null;
  p99: number | null;
  max: number | null;
  inFlight: number;
  procCpu: number | null;
  hostCpu: number | null;
  rssBytes: number | null;
  memUsed: number | null;
  memTotal: number | null;
  load1: number | null;
  load5: number | null;
  load15: number | null;
  threads: number | null;
  openFiles: number | null;
  diskUsed: number | null;
  diskTotal: number | null;
  /** Busy % of each core; servers before it leave these out. */
  cores?: number[] | null;
  /** Network, all interfaces but loopback: bytes and packets per second. */
  netRxBps?: number | null;
  netTxBps?: number | null;
  netRxPps?: number | null;
  netTxPps?: number | null;
  /** Requests in the sample by route; left out when there were none. */
  requests?: Record<string, number>;
};

export type RouteStat = { route: string; count: number; avgMs: number; maxMs: number; errors: number };

export type MetricsSnapshot = {
  startedAt: number;
  uptimeSeconds: number;
  intervalSeconds: number;
  samples: Sample[];
  routes: RouteStat[];
};

const MISSING = '—';
const known = (v: number | null | undefined): v is number => typeof v === 'number' && Number.isFinite(v);

/** The samples of the last `minutes` before `nowMs`, oldest first. */
export function windowSamples(samples: Sample[], minutes: number, nowMs: number): Sample[] {
  const from = nowMs - minutes * 60_000;
  return samples.filter((s) => s.ts > from);
}

// Streaming: each point keeps its identity (its `ts`) and slides left as the
// window moves, over about one poll, so a new second reads as motion rather
// than a redraw. The curve is drawn past both edges and clipped there.
export const STREAM_MS = POLL_MS - 100;
const STREAM_PAD = 2;

/** The window's samples plus `STREAM_PAD` older ones, which shape the curve at the left edge. */
export function streamSamples(samples: Sample[], minutes: number, nowMs: number): Sample[] {
  const from = nowMs - minutes * 60_000;
  const first = samples.findIndex((s) => s.ts > from);
  if (first < 0) return [];
  return samples.slice(Math.max(0, first - STREAM_PAD));
}

/** The time axis: the window, one sample behind the newest, which enters from the right. */
export function streamDomain(minutes: number, nowMs: number, intervalSeconds: number): [number, number] {
  const end = nowMs - intervalSeconds * 1000;
  return [end - minutes * 60_000, end];
}

const TICK_MINUTES: Record<WindowMinutes, number> = { 1: 0.25, 5: 1, 15: 3, 60: 10 };

/** The time axis' ticks: round minutes, so a label keeps its text as it slides. */
export function streamTicks([from, to]: [number, number], minutes: WindowMinutes): number[] {
  const step = TICK_MINUTES[minutes] * 60_000;
  const ticks: number[] = [];
  for (let t = Math.ceil(from / step) * step; t <= to; t += step) ticks.push(t);
  return ticks;
}

export function formatBytes(v: number | null | undefined): string {
  if (!known(v)) return MISSING;
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let n = v;
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${n.toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatMs(v: number | null | undefined): string {
  if (!known(v)) return MISSING;
  if (v >= 1000) return `${(v / 1000).toFixed(2)} s`;
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ms`;
}

export function formatPercent(v: number | null | undefined): string {
  return known(v) ? `${v.toFixed(1)}%` : MISSING;
}

export function formatNumber(v: number | null | undefined, digits = 0): string {
  return known(v) ? v.toFixed(digits) : MISSING;
}

export function formatUptime(seconds: number | null | undefined): string {
  if (!known(seconds)) return MISSING;
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${Math.floor(seconds % 60)}s`;
}

export function formatClock(ts: number): string {
  return new Date(ts).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

/** The window's headline numbers: rates over the window, the rest latest. */
export function summarize(samples: Sample[]) {
  const last = samples[samples.length - 1];
  const requests = samples.reduce((n, s) => n + s.s2xx + s.s3xx + s.s4xx + s.s5xx, 0);
  const errors = samples.reduce((n, s) => n + s.s5xx, 0);
  const p95s = samples.map((s) => s.p95).filter(known);
  return {
    rps: samples.length ? samples.reduce((n, s) => n + s.rps, 0) / samples.length : null,
    p95: p95s.length ? Math.max(...p95s) : null,
    errorRate: requests ? (errors / requests) * 100 : null,
    requests,
    procCpu: last?.procCpu ?? null,
    rssBytes: last?.rssBytes ?? null,
  };
}

/** The kept samples plus the new ones (none twice), the last hour only; the rest of `next` replaces. */
export function mergeSnapshot(prev: MetricsSnapshot | null, next: MetricsSnapshot): MetricsSnapshot {
  if (!prev) return next;
  const last = prev.samples.length ? prev.samples[prev.samples.length - 1].ts : -Infinity;
  const fresh = next.samples.filter((s) => s.ts > last);
  const all = [...prev.samples, ...fresh];
  const newest = all.length ? all[all.length - 1].ts : 0;
  return { ...next, samples: all.filter((s) => s.ts > newest - KEEP_MS) };
}

/** The metrics URL asking only for what came after the last kept sample. */
export function metricsUrl(prev: MetricsSnapshot | null): string {
  const last = prev?.samples.length ? prev.samples[prev.samples.length - 1].ts : null;
  return last == null ? METRICS_PATH : `${METRICS_PATH}?since=${last}`;
}

export type RouteCount = { route: string; count: number };

/** Requests of the window by route, most first. */
export function requestsByRoute(samples: Sample[]): RouteCount[] {
  const counts = new Map<string, number>();
  samples.forEach((s) => Object.entries(s.requests || {}).forEach(([route, n]) => counts.set(route, (counts.get(route) || 0) + n)));
  return [...counts.entries()]
    .map(([route, count]) => ({ route, count }))
    .sort((a, b) => b.count - a.count || a.route.localeCompare(b.route));
}

export const OTHER_ROUTES = 'Other';

/** Requests per second of the `top` routes, and of the rest as `OTHER_ROUTES`, sample by sample. */
export function routeSeries(samples: Sample[], top: string[], secs: number): Record<string, number>[] {
  const per = Math.max(secs, 1e-3);
  return samples.map((s) => {
    const row: Record<string, number> = { ts: s.ts };
    let other = 0;
    top.forEach((r) => { row[r] = 0; });
    Object.entries(s.requests || {}).forEach(([route, n]) => {
      if (top.includes(route)) row[route] = n / per;
      else other += n;
    });
    row[OTHER_ROUTES] = other / per;
    return row;
  });
}

export type CoreUsage = { core: string; now: number | null; avg: number | null };

/** Each core's busy % at the last sample and on average over the window. */
export function coreUsage(samples: Sample[]): CoreUsage[] {
  const withCores = samples.filter((s) => Array.isArray(s.cores) && s.cores.length);
  const last = withCores[withCores.length - 1]?.cores;
  if (!last) return [];
  return last.map((now, i) => {
    const values = withCores.map((s) => s.cores![i]).filter(known);
    return {
      core: `cpu${i}`,
      now: known(now) ? now : null,
      avg: values.length ? values.reduce((a, b) => a + b, 0) / values.length : null,
    };
  });
}

/** Bytes per second as KB/s, MB/s… */
export function formatRate(v: number | null | undefined): string {
  return known(v) ? `${formatBytes(v)}/s` : MISSING;
}
