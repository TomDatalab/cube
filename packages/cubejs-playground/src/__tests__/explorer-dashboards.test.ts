import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));

// eslint-disable-next-line import/first
import {
  changeVisual, dataHeaders, MemberKind, newChart, parseContent, saveDashboard, serialize, toCubeQuery,
} from '../pages/Explorer/dashboards';

const answer = (status: number, body: any = null) => Promise.resolve({
  status, ok: status < 400, json: () => (body == null ? Promise.reject(new Error('empty')) : Promise.resolve(body)),
} as any);

const KINDS: Record<string, MemberKind> = {
  'O.count': 'measure', 'O.total': 'measure', 'O.status': 'dimension', 'O.city': 'dimension', 'O.createdAt': 'time',
};
const kindOf = (f: string) => KINDS[f];

describe('dashboard content', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('round-trips the charts as schema 2', () => {
    const chart = newChart('column', { x: 2, y: 0 }, []);
    chart.cube = 'O';
    chart.wells = { axis: ['O.status'], values: ['O.count'] };
    const { charts, warning } = parseContent(serialize([chart]));
    expect(warning).toBeUndefined();
    expect(charts).toEqual([chart]);
    expect(JSON.parse(serialize([chart])).schema).toBe(2);
  });

  it('opens a schema 1 dashboard as visuals with wells', () => {
    const v1 = JSON.stringify({
      schema: 1,
      charts: [
        { id: 'a', type: 'bar', title: 'By month', layout: { x: 0, y: 0, w: 6, h: 8 }, query: { cube: 'O', measures: ['O.count'], dimensions: ['O.status'], timeDimension: { dimension: 'O.createdAt', granularity: 'week', dateRange: 'Last 30 days' } }, options: { legend: false } },
        { id: 'b', type: 'kpi', query: { cube: 'O', measures: ['O.total', 'O.count'], dimensions: [] } },
        { id: 'c', type: 'table', query: { cube: 'O', measures: ['O.count'], dimensions: ['O.city'] } },
      ],
    });
    const { charts } = parseContent(v1);
    expect(charts[0]).toMatchObject({
      visual: 'column', cube: 'O', wells: { axis: ['O.createdAt'], values: ['O.count'], legend: ['O.status'] },
      time: { granularity: 'week', dateRange: 'Last 30 days' }, format: { legend: 'none' },
    });
    expect(charts[1]).toMatchObject({ visual: 'card', wells: { values: ['O.total'] } });
    expect(charts[2]).toMatchObject({ visual: 'table', wells: { columns: ['O.city', 'O.count'] } });
  });

  it('parses bad content into an empty dashboard with a warning', () => {
    expect(parseContent('not json')).toMatchObject({ charts: [], warning: expect.stringContaining('could not be read') });
    const mixed = parseContent(JSON.stringify({ charts: [{ visual: 'hologram' }, { visual: 'card', layout: { x: 99, w: 40 } }] }));
    expect(mixed.charts).toHaveLength(1);
    expect(mixed.charts[0].layout).toMatchObject({ x: 11, w: 12, h: 4 });
    expect(mixed.warning).toContain('1 chart(s)');
  });

  it('keeps only the wells a visual has, cut to their size', () => {
    const { charts } = parseContent(JSON.stringify({ charts: [{ visual: 'pie', wells: { axis: ['O.status', 'O.city'], values: ['O.count', 'O.total'], size: ['O.total'] } }] }));
    expect(charts[0].wells).toEqual({ axis: ['O.status'], values: ['O.count'] });
  });

  it('builds the load query from the wells', () => {
    const c = newChart('line', { x: 0, y: 0 }, []);
    expect(toCubeQuery(c, kindOf)).toBeNull();
    c.wells = { axis: ['O.createdAt'], values: ['O.count'], legend: ['O.status'] };
    c.time = { granularity: 'month', dateRange: 'Last 12 months', filter: null };
    expect(toCubeQuery(c, kindOf)).toEqual({
      limit: 1000,
      measures: ['O.count'],
      dimensions: ['O.status'],
      timeDimensions: [{ dimension: 'O.createdAt', granularity: 'month', dateRange: 'Last 12 months' }],
      order: { 'O.createdAt': 'asc' },
    });

    const pie = newChart('donut', { x: 0, y: 0 }, []);
    pie.wells = { axis: ['O.city'], values: ['O.total'] };
    pie.time = { granularity: 'month', dateRange: 'Last 7 days', filter: 'O.createdAt' };
    expect(toCubeQuery(pie, kindOf)).toEqual({
      limit: 1000,
      measures: ['O.total'],
      dimensions: ['O.city'],
      timeDimensions: [{ dimension: 'O.createdAt', dateRange: 'Last 7 days' }],
      order: { 'O.total': 'desc' },
    });

    const scatter = newChart('scatter', { x: 0, y: 0 }, []);
    scatter.wells = { values: ['O.count'] };
    expect(toCubeQuery(scatter, kindOf)).toBeNull();
  });

  it('changes the visual keeping the wells both have', () => {
    const c = newChart('column', { x: 0, y: 0 }, []);
    c.wells = { axis: ['O.status'], values: ['O.count', 'O.total'], legend: ['O.city'] };
    const pie = changeVisual(c, 'pie');
    expect(pie).toMatchObject({ visual: 'pie', title: 'Pie chart', wells: { axis: ['O.status'], values: ['O.count'] } });
    expect(changeVisual({ ...c, title: 'Mine' }, 'line').title).toBe('Mine');
  });

  it('reads a format over the defaults, dropping what does not fit', () => {
    const { charts, settings } = parseContent(JSON.stringify({
      settings: { sync: false },
      charts: [{ visual: 'line', format: { curve: 'step', dots: 'stars', yMax: 50, yMin: 'x', smooth: false, minBarHeight: -3, brush: true } }],
    }));
    expect(settings).toEqual({ sync: false, sources: [], layout: 'grid' });
    expect(charts[0].format).toMatchObject({ curve: 'step', dots: 'none', yMax: 50, yMin: null, minBarHeight: 0, brush: true, animate: true });
    // The first schema 2 format's `smooth: false` is a linear curve.
    expect(parseContent(JSON.stringify({ charts: [{ visual: 'line', format: { smooth: false } }] })).charts[0].format.curve).toBe('linear');
    expect(parseContent(JSON.stringify({ charts: [] })).settings).toEqual({ sync: true, sources: [], layout: 'grid' });
  });

  it('scopes data requests to the dashboard workspace', () => {
    expect(dataHeaders('ws-1')).toEqual({ Authorization: 'session', 'X-Cube-Workspace': 'ws-1' });
  });

  it('reports a save conflict instead of overwriting', async () => {
    const fetch = vi.fn().mockReturnValueOnce(answer(409, { error: 'stale' })).mockReturnValueOnce(answer(200, { version: 4 }));
    vi.stubGlobal('fetch', fetch);
    const d = { id: 'd1', name: ' Sales ', version: 3, charts: [] };

    expect(await saveDashboard('/cube', d)).toEqual({ conflict: true });
    expect(await saveDashboard('/cube', d)).toEqual({ ok: true, version: 4 });
    const [url, init] = fetch.mock.calls[0];
    expect(url).toBe('/cube/v1/objects/d1');
    expect(init.method).toBe('PUT');
    expect(JSON.parse(init.body)).toEqual({ name: 'Sales', content: serialize([]), version: 3 });
  });
});

describe('a filter\'s saved settings', () => {
  it('keeps the visuals it applies to, and drops anything else', () => {
    const raw = {
      schema: 2,
      charts: [{
        id: 'f', visual: 'slicerDropdown', title: '', layout: { x: 0, y: 0, w: 3, h: 3 }, wells: { field: ['R.basin'] },
        slicer: { targets: ['c1', 7, 'c2'], byName: true },
      }],
    };
    const [f] = parseContent(JSON.stringify(raw)).charts;
    expect(f.slicer).toMatchObject({ targets: ['c1', 'c2'], byName: true });
    expect(parseContent(JSON.stringify({ ...raw, charts: [{ ...raw.charts[0], slicer: {} }] })).charts[0].slicer!.targets).toEqual([]);
  });
});
