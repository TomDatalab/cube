import { describe, expect, it } from 'vitest';

import {
  formatBytes, formatMs, formatPercent, formatUptime, mergeSnapshot, metricsUrl, Sample, summarize, windowSamples,
} from '../pages/Dashboard/metrics';

const sample = (ts: number, extra: Partial<Sample> = {}): Sample => ({
  ts, rps: 1, s2xx: 5, s3xx: 0, s4xx: 0, s5xx: 0, p50: 1, p95: 2, p99: 3, max: 4, inFlight: 0,
  procCpu: 1, hostCpu: 2, rssBytes: 1024, memUsed: 1, memTotal: 2, load1: 0, load5: 0, load15: 0,
  threads: 1, openFiles: 1, diskUsed: 1, diskTotal: 2, ...extra,
});

describe('dashboard metrics', () => {
  it('keeps the samples of the window', () => {
    const now = 10 * 60_000;
    const samples = [sample(0), sample(now - 5 * 60_000), sample(now - 60_000), sample(now)];
    expect(windowSamples(samples, 5, now).map((s) => s.ts)).toEqual([now - 60_000, now]);
    expect(windowSamples(samples, 15, now)).toHaveLength(4);
  });

  it('formats missing values', () => {
    expect(formatBytes(null)).toBe('—');
    expect(formatMs(undefined)).toBe('—');
    expect(formatPercent(Number.NaN)).toBe('—');
    expect(formatUptime(null)).toBe('—');
  });

  it('formats values', () => {
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(1536 * 1024)).toBe('1.5 MB');
    expect(formatMs(4.25)).toBe('4.3 ms');
    expect(formatMs(250)).toBe('250 ms');
    expect(formatMs(1500)).toBe('1.50 s');
    expect(formatPercent(12.345)).toBe('12.3%');
    expect(formatUptime(3725)).toBe('1h 2m');
    expect(formatUptime(90061)).toBe('1d 1h');
    expect(formatUptime(65)).toBe('1m 5s');
  });

  it('summarizes a window', () => {
    const s = summarize([sample(1, { rps: 2, p95: 10 }), sample(2, { rps: 4, p95: 30, s5xx: 5, procCpu: 7 })]);
    expect(s.rps).toBe(3);
    expect(s.p95).toBe(30);
    expect(s.errorRate).toBeCloseTo((5 / 15) * 100);
    expect(s.procCpu).toBe(7);
  });

  it('summarizes an empty window', () => {
    expect(summarize([])).toMatchObject({ rps: null, p95: null, errorRate: null, procCpu: null });
  });

  it('asks only for the samples after the last one, and merges them once', () => {
    const snap = (samples: Sample[]) => ({ startedAt: 0, uptimeSeconds: 9, intervalSeconds: 1, samples, routes: [] });
    expect(metricsUrl(null)).toBe('/cube-system/v1/metrics');
    const first = mergeSnapshot(null, snap([sample(1000), sample(2000)]));
    expect(metricsUrl(first)).toBe('/cube-system/v1/metrics?since=2000');
    const next = mergeSnapshot(first, { ...snap([sample(2000), sample(3000)]), uptimeSeconds: 10 });
    expect(next.samples.map((s) => s.ts)).toEqual([1000, 2000, 3000]);
    expect(next.uptimeSeconds).toBe(10);
    // Past an hour the oldest go.
    const later = mergeSnapshot(next, snap([sample(3000 + 60 * 60 * 1000)]));
    expect(later.samples.map((s) => s.ts)).toEqual([3000 + 60 * 60 * 1000]);
  });
});
