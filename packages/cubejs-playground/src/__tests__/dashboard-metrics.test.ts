import { describe, expect, it } from 'vitest';

import {
  formatBytes, formatMs, formatPercent, formatUptime, mergeSnapshot, metricsUrl, Sample, streamDomain, streamSamples, streamTicks,
  summarize, windowSamples,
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

  it('streams the window with samples past both edges', () => {
    const now = 10 * 60_000;
    const samples = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map((m) => sample(m * 60_000));
    // Two samples before the window keep the curve's left edge still.
    expect(streamSamples(samples, 5, now).map((s) => s.ts / 60_000)).toEqual([4, 5, 6, 7, 8, 9, 10]);
    expect(streamSamples(samples, 60, now)).toHaveLength(11);
    expect(streamSamples([], 5, now)).toEqual([]);
  });

  it('ends the domain a sample behind, so the newest enters from the right', () => {
    expect(streamDomain(5, 600_000, 1)).toEqual([300_000 - 1000, 599_000]);
  });

  it('ticks on round times, which slide with the window instead of changing', () => {
    const m = 60_000;
    expect(streamTicks([10 * m + 1000, 15 * m + 1000], 5)).toEqual([11 * m, 12 * m, 13 * m, 14 * m, 15 * m]);
    expect(streamTicks([10 * m + 1000, 25 * m + 1000], 15)).toEqual([12 * m, 15 * m, 18 * m, 21 * m, 24 * m]);
    expect(streamTicks([0, 60 * m], 60)).toEqual([0, 10 * m, 20 * m, 30 * m, 40 * m, 50 * m, 60 * m]);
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
