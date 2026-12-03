// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));

// eslint-disable-next-line import/first
import { ChartView } from '../pages/Explorer/ChartView';
// eslint-disable-next-line import/first
import { ChartSpec, emptyQuery, newChart } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import { parseMeta } from '../pages/Explorer/meta';

const cubes = parseMeta({
  cubes: [{
    name: 'Orders',
    title: 'Orders',
    measures: [{ name: 'Orders.count', title: 'Orders Count', shortTitle: 'Count', type: 'count' }],
    dimensions: [
      { name: 'Orders.status', title: 'Status', type: 'string' },
      { name: 'Orders.createdAt', title: 'Created at', type: 'time' },
    ],
  }],
});

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

function chart(type: ChartSpec['type'], query: Partial<ChartSpec['query']>): ChartSpec {
  const c = newChart(type, { x: 0, y: 0 }, []);
  c.query = { ...emptyQuery(), cube: 'Orders', ...query };
  return c;
}

describe('ChartView', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    fetchMock = vi.fn();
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

  async function render(c: ChartSpec) {
    await act(async () => {
      root.render(createElement(ChartView, { basePath: '/cube', workspaceId: 'ws-1', chart: c, cubes }));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it('asks for nothing until it has a member', async () => {
    await render(chart('bar', {}));
    expect(fetchMock).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="chart-hint"]')).not.toBeNull();
  });

  it('shows a KPI as the sum of its measure, queried in the dashboard workspace', async () => {
    fetchMock.mockReturnValue(answer(200, { data: [{ 'Orders.count': '1200' }, { 'Orders.count': '34' }] }));
    await render(chart('kpi', { measures: ['Orders.count'], dimensions: ['Orders.status'] }));

    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/cube/v1/load');
    expect(init.headers).toMatchObject({ Authorization: 'session', 'X-Cube-Workspace': 'ws-1' });
    expect(JSON.parse(init.body).query).toEqual({ limit: 1000, measures: ['Orders.count'], dimensions: ['Orders.status'] });
    expect(host.querySelector('[data-testid="chart-kpi"]')?.textContent).toBe('1,234Count');
  });

  it('lists rows in a table with member titles', async () => {
    fetchMock.mockReturnValue(answer(200, { data: [{ 'Orders.status': 'paid', 'Orders.count': '3' }] }));
    await render(chart('table', { measures: ['Orders.count'], dimensions: ['Orders.status'] }));
    const table = host.querySelector('[data-testid="chart-table"]')!;
    expect([...table.querySelectorAll('th')].map((t) => t.textContent)).toEqual(['Status', 'Count']);
    expect([...table.querySelectorAll('td')].map((t) => t.textContent)).toEqual(['paid', '3']);
  });

  it('shows the error of an unknown member in the chart only', async () => {
    fetchMock.mockReturnValue(answer(400, { error: "'Orders.gone' not found" }));
    await render(chart('bar', { measures: ['Orders.gone'] }));
    expect(host.querySelector('[data-testid="chart-error"]')?.textContent).toContain('Orders.gone');
  });
});
