// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));
vi.mock('../components/kit', async (load) => ({ ...(await load<any>()), notify: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

// eslint-disable-next-line import/first
import { applyLayout, DashboardEditor } from '../pages/Explorer/DashboardEditor';
// eslint-disable-next-line import/first
import { newChart, serialize } from '../pages/Explorer/dashboards';

const META = {
  cubes: [{
    name: 'Orders',
    title: 'Orders',
    measures: [{ name: 'Orders.count', title: 'Count', type: 'count' }],
    dimensions: [{ name: 'Orders.status', title: 'Status', type: 'string' }],
  }],
};

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

function object(canWrite: boolean, charts = serialize([])) {
  return {
    id: 'd1', workspaceId: 'ws-1', type: 'dashboard', name: 'Sales', version: 3, encoding: 'utf8', content: charts, canWrite,
  };
}

describe('DashboardEditor', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let fetchMock: ReturnType<typeof vi.fn>;
  let saveStatus = 200;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    saveStatus = 200;
    fetchMock = vi.fn((url: string, init: any = {}) => {
      if (url === '/cube/v1/meta') return answer(200, META);
      if (url === '/cube/v1/objects/d1' && init.method === 'PUT') {
        return saveStatus === 200 ? answer(200, { version: 4 }) : answer(saveStatus, { error: 'stale' });
      }
      if (url === '/cube/v1/objects/d1') return answer(200, (globalThis as any).__object);
      return answer(404, { error: `unexpected ${url}` });
    });
    vi.stubGlobal('fetch', fetchMock);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  async function render(obj: any) {
    (globalThis as any).__object = obj;
    await act(async () => {
      root.render(createElement(MemoryRouter, null, createElement(DashboardEditor, { basePath: '/cube', id: 'd1' })));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  const q = (sel: string) => host.querySelector(sel) as HTMLElement | null;

  it('adds a chart from the palette and saves it with the opened version', async () => {
    await render(object(true));
    expect(q('[data-testid="unsaved"]')).toBeNull();

    await act(async () => q('[data-testid="palette-kpi"]')!.click());
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
    // The new chart opens on its Cube ear.
    expect(q('[data-testid="ear-panel-cube"]')).not.toBeNull();

    await act(async () => q('[data-testid="save-dashboard"]')!.click());
    const put = fetchMock.mock.calls.find(([, init]) => init?.method === 'PUT')!;
    const body = JSON.parse(put[1].body);
    expect(body.version).toBe(3);
    expect(body.name).toBe('Sales');
    expect(JSON.parse(body.content).charts.map((c: any) => c.type)).toEqual(['kpi']);
    expect(q('[data-testid="unsaved"]')).toBeNull();
  });

  it('says so when someone saved first, without overwriting', async () => {
    saveStatus = 409;
    await render(object(true));
    await act(async () => q('[data-testid="palette-bar"]')!.click());
    await act(async () => q('[data-testid="save-dashboard"]')!.click());
    expect(q('[data-testid="save-conflict"]')?.textContent).toContain('Nothing was overwritten');
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
  });

  it('opens read only for a viewer', async () => {
    const chart = newChart('table', { x: 0, y: 0 }, []);
    await render(object(false, serialize([chart])));
    expect(host.textContent).toContain('Read only');
    expect(q('[data-testid="palette-bar"]')).toBeNull();
    expect(q('[data-testid="save-dashboard"]')).toBeNull();
    expect((q('input[aria-label="Dashboard name"]') as HTMLInputElement).disabled).toBe(true);
    expect(q(`[data-testid="chart-${chart.id}"]`)).not.toBeNull();
  });

  it('opens a chart ear and edits its query', async () => {
    const chart = newChart('bar', { x: 0, y: 0 }, []);
    chart.query.cube = 'Orders';
    await render(object(true, serialize([chart])));

    await act(async () => q(`[data-testid="chart-${chart.id}"] [data-testid="ear-measures"]`)!.click());
    expect(q('[data-testid="ear-panel-measures"]')?.textContent).toContain('Count');
    await act(async () => (q('[data-testid="ear-panel-measures"] button[role="checkbox"]') as HTMLButtonElement).click());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
    const load = fetchMock.mock.calls.find(([url]) => url === '/cube/v1/load');
    expect(JSON.parse(load![1].body).query.measures).toEqual(['Orders.count']);
  });

  it('shows a dashboard it cannot open', async () => {
    fetchMock.mockImplementation(() => answer(404, { error: 'object not found' }));
    await render(null);
    expect(q('[data-testid="editor-error"]')?.textContent).toBe('object not found');
  });
});

describe('applyLayout', () => {
  it('keeps the same array when nothing moved, else the new positions', () => {
    const chart = newChart('bar', { x: 0, y: 0 }, []);
    const charts = [chart];
    expect(applyLayout(charts, [{ i: chart.id, x: 0, y: 0, w: 6, h: 8 }])).toBe(charts);
    expect(applyLayout(charts, [{ i: chart.id, x: 6, y: 2, w: 4, h: 5 }])[0].layout).toEqual({ x: 6, y: 2, w: 4, h: 5 });
  });
});
