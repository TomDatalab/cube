// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter, Route } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let isAdmin = true;
vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../hooks', () => ({
  usePlaygroundContext: () => ({ basePath: '/cube' }),
  useRbac: () => ({ isAdmin, session: { token: 't', user: { id: 'u' } } }),
  useIsMounted: () => () => true,
}));

// eslint-disable-next-line import/first
import { StorageMonitorRoute } from '../pages/Storage/StorageMonitorPage';
// eslint-disable-next-line import/first
import { mergeMonitor } from '../pages/Storage/storageApi';

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

const T0 = 1_796_574_761_443;
const sample = (at: number, extra: Record<string, any> = {}) => ({
  at,
  up: true,
  error: null,
  s3LatencyMs: 4.2,
  s3Up: true,
  datanodes: 1,
  healthyDatanodes: 1,
  pipelines: 1,
  containers: 3,
  openContainers: 1,
  missingContainers: 0,
  underReplicated: 2,
  capacity: 1000,
  used: 250,
  remaining: 750,
  committed: 300,
  filesystemCapacity: 2000,
  filesystemUsed: 1000,
  volumes: 1,
  buckets: 1,
  keys: 5,
  keysPendingDeletion: 7,
  openKeys: 2,
  bucketBytes: 2048,
  bucketKeys: 12,
  writesPerMin: null,
  readsPerMin: null,
  deletesPerMin: null,
  listsPerMin: null,
  failuresPerMin: null,
  ...extra,
});
const DATANODE = {
  uuid: 'dn1',
  hostname: 'ozone-dn-1',
  state: 'HEALTHY',
  opState: 'IN_SERVICE',
  lastHeartbeat: T0,
  storageReport: { capacity: 1000, used: 250, remaining: 750 },
  containers: 3,
  openContainers: 1,
  version: '2.2.1',
};

describe('StorageMonitorPage', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let urls: string[];
  let reply: (url: string) => Promise<any>;
  let at: string;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] });
    isAdmin = true;
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    urls = [];
    reply = () => answer(200, { refreshSeconds: 15, samples: [sample(T0)], datanodes: [DATANODE] });
    vi.stubGlobal('fetch', vi.fn((url: string) => {
      urls.push(url);
      return reply(url);
    }));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  const flush = () => act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });

  async function open() {
    await act(async () => {
      root.render(createElement(MemoryRouter, { initialEntries: ['/storage'] },
        createElement(Route, { exact: true, path: '/storage', component: StorageMonitorRoute }),
        createElement(Route, { path: '*', render: ({ location }: any) => { at = location.pathname; return null; } })));
    });
    await flush();
    await flush();
  }

  const kpis = () => [...host.querySelectorAll('[data-testid="storage-kpi"]')].map((k) => k.textContent || '');

  it('shows the latest sample as KPIs, the charts and the datanodes', async () => {
    await open();

    expect(urls).toEqual(['/cube/v1/storage/monitor']);
    expect(host.querySelector('h1')?.textContent).toBe('Storage Monitor');
    const k = kpis();
    expect(k).toHaveLength(7);
    expect(k[0]).toContain('Up');
    expect(k[1]).toContain('1 / 1');
    expect(k[2]).toContain('25.0%');
    expect(k[2]).toContain('250 B of 1000 B');
    expect(k[3]).toContain('12');
    expect(k[3]).toContain('2.0 KB');
    expect(k[4]).toContain('4.2 ms');
    expect(k[5]).toContain('1 / 3');
    expect(k[5]).toContain('2 under-replicated');
    expect(k[6]).toContain('7');
    expect(k[6]).toContain('2 open keys');
    expect(host.querySelectorAll('[data-testid="storage-chart"]')).toHaveLength(5);
    expect(host.textContent).toContain('ozone-dn-1');
    expect(host.textContent).toContain('HEALTHY');
    expect(host.textContent).toContain('2.2.1');
    expect(host.querySelector('[data-testid="storage-live"]')?.textContent).toContain('Live');
  });

  it('says Down with the error, and — for what did not answer', async () => {
    reply = () => answer(200, {
      refreshSeconds: 15,
      samples: [sample(T0, { up: false, error: 'SCM unreachable', datanodes: null, healthyDatanodes: null, s3LatencyMs: null })],
      datanodes: [],
    });
    await open();
    const k = kpis();
    expect(k[0]).toContain('Down');
    expect(k[0]).toContain('SCM unreachable');
    expect(k[1]).toContain('— / —');
    expect(k[4]).toContain('—');
  });

  it('polls every refreshSeconds for the samples since the last one, and merges them', async () => {
    await open();
    reply = () => answer(200, { refreshSeconds: 15, samples: [sample(T0 + 15_000, { bucketKeys: 13 })], datanodes: [DATANODE] });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(14_000);
    });
    expect(urls).toHaveLength(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    await flush();

    expect(urls[1]).toBe(`/cube/v1/storage/monitor?since=${T0}`);
    expect(kpis()[3]).toContain('13');
  });

  it('stops polling while paused', async () => {
    await open();
    await act(async () => (host.querySelector('[data-testid="storage-pause"]') as HTMLButtonElement).click());
    expect(host.querySelector('[data-testid="storage-live"]')?.textContent).toContain('Paused');

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(urls).toHaveLength(1);

    await act(async () => (host.querySelector('[data-testid="storage-pause"]') as HTMLButtonElement).click());
    await flush();
    expect(urls[1]).toBe(`/cube/v1/storage/monitor?since=${T0}`);
  });

  it('says the monitor is off on a 503', async () => {
    reply = () => answer(503, { error: 'Storage monitor is off (CUBE_STORAGE_MONITOR)' });
    await open();
    const off = host.querySelector('[data-testid="storage-monitor-off"]');
    expect(off?.textContent).toContain('monitor is off');
    expect(off?.textContent).toContain('CUBE_STORAGE_MONITOR');
    expect(kpis()).toHaveLength(0);
  });

  it('says it is for platform admins on a 403, and stops asking', async () => {
    reply = () => answer(403, { error: 'Forbidden' });
    await open();
    expect(host.querySelector('[data-testid="storage-monitor-forbidden"]')?.textContent).toContain('platform admins only');
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(urls).toHaveLength(1);
  });

  it('sends anyone but a platform admin to the files', async () => {
    isAdmin = false;
    await open();
    expect(at).toBe('/storage/files');
    expect(urls).toHaveLength(0);
  });
});

describe('mergeMonitor', () => {
  it('adds only the new samples and keeps the last hour', () => {
    const prev = { refreshSeconds: 15, samples: [sample(T0 - 3_700_000), sample(T0)], datanodes: [] } as any;
    const next = { refreshSeconds: 30, samples: [sample(T0), sample(T0 + 15_000)], datanodes: [DATANODE] } as any;
    const merged = mergeMonitor(prev, next);
    expect(merged.samples.map((s) => s.at)).toEqual([T0, T0 + 15_000]);
    expect(merged.refreshSeconds).toBe(30);
    expect(merged.datanodes).toHaveLength(1);
  });
});
