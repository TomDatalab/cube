// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const apiFetch = vi.fn();
vi.mock('../hooks', () => ({ usePlaygroundContext: () => ({ cubejsToken: 'pg-token' }) }));
vi.mock('../shared/auth', () => ({ authHeaders: () => ({}) }));
vi.mock('../shared/helpers', () => ({ apiFetch: (...args: any[]) => apiFetch(...args) }));

// eslint-disable-next-line import/first
import { DashboardPage } from '../pages/Dashboard/DashboardPage';

const sample = (ts: number) => ({
  ts, rps: 2, s2xx: 10, s3xx: 0, s4xx: 0, s5xx: 0, p50: 3, p95: 12, p99: 20, max: 30, inFlight: 1,
  procCpu: 4.5, hostCpu: 10, rssBytes: 50 * 1048576, memUsed: 2 * 1073741824, memTotal: 8 * 1073741824,
  load1: 0.5, load5: 0.4, load15: 0.3, threads: 20, openFiles: 40, diskUsed: 10, diskTotal: 100,
  cores: [12, 40], netRxBps: 2048, netTxBps: 1024, netRxPps: 20, netTxPps: 10, requests: { '/cube/v1/load': 3 },
});

const respond = (status: number, body: any) => Promise.resolve({ ok: status < 400, status, json: () => Promise.resolve(body) });

describe('DashboardPage', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    apiFetch.mockReset();
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  async function render() {
    await act(async () => {
      root.render(createElement(DashboardPage));
    });
    await act(async () => {
      await Promise.resolve();
    });
  }

  it('asks for the metrics with the token and shows the numbers', async () => {
    apiFetch.mockReturnValue(respond(200, {
      startedAt: 0, uptimeSeconds: 3725, intervalSeconds: 5,
      samples: [sample(1_000_000), sample(1_005_000)],
      routes: [{ route: '/cube/v1/load', count: 3, avgMs: 40, maxMs: 90, errors: 0 }],
    }));
    await render();

    expect(apiFetch).toHaveBeenCalledWith('/cube-system/v1/metrics', { headers: { Authorization: 'pg-token' } });
    expect(host.querySelector('h1')?.textContent).toBe('Server Monitor');
    const kpis = [...host.querySelectorAll('[data-testid="dashboard-kpi"]')].map((k) => k.textContent);
    expect(kpis).toHaveLength(6);
    expect(kpis[0]).toContain('2.00');
    expect(kpis[1]).toContain('12 ms');
    expect(kpis[2]).toContain('0.0%');
    expect(kpis[3]).toContain('4.5%');
    expect(kpis[4]).toContain('50.0 MB');
    expect(kpis[5]).toContain('1h 2m');
    expect(host.querySelectorAll('[data-testid="dashboard-chart"]')).toHaveLength(12);
    const text = host.textContent || '';
    ['Requests per second, by API', 'Requests by API in the window', 'CPU by core', 'Network'].forEach((title) => expect(text).toContain(title));
    // It opens on the last minute.
    const pressed = [...host.querySelectorAll('button[aria-pressed="true"]')].map((b) => b.textContent);
    expect(pressed).toEqual(['1 min']);
  });

  it('says so where the requests would be drawn when there are none', async () => {
    const quiet = { ...sample(1_000_000), s2xx: 0, requests: undefined };
    apiFetch.mockReturnValue(respond(200, {
      startedAt: 0, uptimeSeconds: 10, intervalSeconds: 1, samples: [quiet, { ...quiet, ts: 1_001_000 }], routes: [],
    }));
    await render();
    const notes = [...host.querySelectorAll('[data-testid="no-requests"]')].map((n) => n.textContent);
    expect(notes).toHaveLength(3);
    expect(notes[0]).toContain("Monitor's own polling is not counted");
  });

  it('switches the window', async () => {
    apiFetch.mockReturnValue(respond(200, { startedAt: 0, uptimeSeconds: 1, intervalSeconds: 5, samples: [sample(1)], routes: [] }));
    await render();
    const button = [...host.querySelectorAll('button')].find((b) => b.textContent === '1 h')!;
    act(() => button.click());
    expect(button.getAttribute('aria-pressed')).toBe('true');
  });

  it('shows the error', async () => {
    apiFetch.mockReturnValue(respond(403, { error: 'Permission denied: platform admins only' }));
    await render();
    expect(host.querySelector('[data-testid="dashboard-error"]')?.textContent).toContain('platform admins only');
    expect(host.querySelectorAll('[data-testid="dashboard-kpi"]')).toHaveLength(0);
  });
});
