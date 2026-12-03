// The server's performance numbers (`/cube-system/v1/metrics`) and how the
// Dashboard shows them.

export const METRICS_PATH = '/cube-system/v1/metrics';
export const POLL_MS = 5000;
export const WINDOWS = [5, 15, 60] as const;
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
  if (h > 0) return `${h}h ${m}min`;
  return `${m}min ${Math.floor(seconds % 60)}s`;
}

export function formatClock(ts: number): string {
  return new Date(ts).toLocaleTimeString('pt-BR', { hour: '2-digit', minute: '2-digit', second: '2-digit' });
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
