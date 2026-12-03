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
import { ChartBody, ChartView, lookup } from '../pages/Explorer/ChartView';
// eslint-disable-next-line import/first
import { ChartSpec, newChart } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import { parseMeta } from '../pages/Explorer/meta';
// eslint-disable-next-line import/first
import { VISUAL_IDS, VisualId } from '../pages/Explorer/visuals';

const cubes = parseMeta({
  cubes: [{
    name: 'Orders',
    title: 'Orders',
    measures: [
      { name: 'Orders.count', title: 'Orders Count', shortTitle: 'Count', type: 'count' },
      { name: 'Orders.total', title: 'Total', type: 'sum' },
    ],
    dimensions: [
      { name: 'Orders.status', title: 'Status', type: 'string' },
      { name: 'Orders.city', title: 'City', type: 'string' },
      { name: 'Orders.createdAt', title: 'Created at', type: 'time' },
    ],
  }],
});

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

function chart(visual: VisualId, wells: ChartSpec['wells']): ChartSpec {
  const c = newChart(visual, { x: 0, y: 0 }, []);
  c.cube = 'Orders';
  c.wells = wells;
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
      root.render(createElement(ChartView, {
        basePath: '/cube', workspaceId: 'ws-1', chart: c, cubes,
      }));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  it('asks for nothing until its required wells are filled', async () => {
    await render(chart('column', { axis: ['Orders.status'] }));
    expect(fetchMock).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="chart-hint"]')?.textContent).toContain('Y-axis');
  });

  it('shows a card as the sum of its measure, queried in the dashboard workspace', async () => {
    fetchMock.mockReturnValue(answer(200, { data: [{ 'Orders.count': '1200' }, { 'Orders.count': '34' }] }));
    await render(chart('card', { values: ['Orders.count'] }));

    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/cube/v1/load');
    expect(init.headers).toMatchObject({ Authorization: 'session', 'X-Cube-Workspace': 'ws-1' });
    expect(JSON.parse(init.body).query).toEqual({ limit: 1000, measures: ['Orders.count'] });
    expect(host.querySelector('[data-testid="chart-kpi"]')?.textContent).toBe('1,234Count');
  });

  it('lists rows in a table with field titles', async () => {
    fetchMock.mockReturnValue(answer(200, { data: [{ 'Orders.status': 'paid', 'Orders.count': '3' }] }));
    await render(chart('table', { columns: ['Orders.status', 'Orders.count'] }));
    const table = host.querySelector('[data-testid="chart-table"]')!;
    expect(Array.from(table.querySelectorAll('th')).map((t) => t.textContent)).toEqual(['Status', 'Count']);
    expect(Array.from(table.querySelectorAll('td')).map((t) => t.textContent)).toEqual(['paid', '3']);
  });

  it('shows the error of an unknown member in the chart only', async () => {
    fetchMock.mockReturnValue(answer(400, { error: "'Orders.gone' not found" }));
    await render(chart('card', { values: ['Orders.count'] }));
    expect(host.querySelector('[data-testid="chart-error"]')?.textContent).toContain('Orders.gone');
  });
});

describe('every visual', () => {
  const rows = [
    { 'Orders.status': 'paid', 'Orders.city': 'Rio', 'Orders.createdAt.month': '2026-01-01T00:00:00.000', 'Orders.count': '3', 'Orders.total': '30' },
    { 'Orders.status': 'open', 'Orders.city': 'SP', 'Orders.createdAt.month': '2026-02-01T00:00:00.000', 'Orders.count': '5', 'Orders.total': '-8' },
  ];
  const WELLS: Partial<Record<VisualId, ChartSpec['wells']>> = {
    rangeArea: { axis: ['Orders.status'], values: ['Orders.count'], values2: ['Orders.total'] },
    pyramid: { axis: ['Orders.status'], values: ['Orders.count'], values2: ['Orders.total'] },
    combo: { axis: ['Orders.createdAt'], values: ['Orders.count'], values2: ['Orders.total'] },
    scatter: { values: ['Orders.count'], values2: ['Orders.total'], details: ['Orders.city'] },
    bubble: { values: ['Orders.count'], values2: ['Orders.total'], size: ['Orders.count'], details: ['Orders.city'] },
    gauge: { values: ['Orders.count'], values2: ['Orders.total'] },
    treemap: { axis: ['Orders.status'], details: ['Orders.city'], values: ['Orders.count'] },
    sunburst: { axis: ['Orders.status'], details: ['Orders.city'], values: ['Orders.count'] },
    card: { values: ['Orders.count'], axis: ['Orders.createdAt'] },
    table: { columns: ['Orders.status', 'Orders.count'] },
    rangeBar: { axis: ['Orders.status'], low: ['Orders.count'], high: ['Orders.total'] },
    timeline: { axis: ['Orders.status'], low: ['Orders.count'], high: ['Orders.total'] },
    candlestick: { axis: ['Orders.status'], open: ['Orders.count'], high: ['Orders.total'], low: ['Orders.count'], close: ['Orders.total'] },
    boxPlot: { axis: ['Orders.status'], qmin: ['Orders.count'], q1: ['Orders.count'], median: ['Orders.total'], q3: ['Orders.total'], qmax: ['Orders.total'] },
    twoLevelPie: { axis: ['Orders.status'], details: ['Orders.city'], values: ['Orders.count'] },
    nightingale: { axis: ['Orders.status'], values: ['Orders.count'] },
  };
  const EVERYTHING = {
    labels: true, labelBackground: true, fill: 'gradient', axisTitles: true, xInterval: 'all', xAngle: -45, yMin: 0, yMax: 100,
    biaxial: true, curve: 'step', dashed: true, dots: 'ring', connectNulls: true, fillByValue: true, stackBySign: true,
    barShape: 'triangle', barBackground: true, minBarHeight: 4, reference: 'average', trendLine: true, brush: true, zoom: true,
    comboLine: 'area', jointLine: true, pieAngle: 'half', activeShape: true, pieLabel: 'name', gaugeStyle: 'needle',
    radarMax: 10, treemapGap: 4, trendStyle: 'bar', legend: 'right', legendIcon: 'square', tooltip: 'default',
  } as const;

  it.each(VISUAL_IDS)('%s draws without failing', (visual) => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    const host = document.createElement('div');
    const root = createRoot(host);
    const c = chart(visual, WELLS[visual] ?? { axis: ['Orders.status'], values: ['Orders.count'], legend: ['Orders.city'] });
    c.format.labels = true;
    expect(() => act(() => root.render(createElement(ChartBody, { chart: c, rows, look: lookup(cubes) })))).not.toThrow();
    act(() => root.unmount());
  });

  it.each(VISUAL_IDS)('%s draws with every format option on', (visual) => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    const host = document.createElement('div');
    const root = createRoot(host);
    const c = chart(visual, WELLS[visual] ?? { axis: ['Orders.status', 'Orders.city'], values: ['Orders.count', 'Orders.total'], legend: ['Orders.city'] });
    c.format = { ...c.format, ...EVERYTHING, vertical: visual === 'line' };
    expect(() => act(() => root.render(createElement(ChartBody, { chart: c, rows, look: lookup(cubes), syncId: 'dash' })))).not.toThrow();
    act(() => root.unmount());
  });
});
