import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));

// eslint-disable-next-line import/first
import {
  dataHeaders, emptyQuery, newChart, parseContent, saveDashboard, serialize, toCubeQuery,
} from '../pages/Explorer/dashboards';

const answer = (status: number, body: any = null) => Promise.resolve({
  status, ok: status < 400, json: () => (body == null ? Promise.reject(new Error('empty')) : Promise.resolve(body)),
} as any);

describe('dashboard content', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('round-trips the charts', () => {
    const chart = newChart('bar', { x: 2, y: 0 }, []);
    chart.query = { ...emptyQuery(), cube: 'Orders', measures: ['Orders.count'] };
    const { charts, warning } = parseContent(serialize([chart]));
    expect(warning).toBeUndefined();
    expect(charts).toEqual([chart]);
    expect(JSON.parse(serialize([chart])).schema).toBe(1);
  });

  it('parses bad content into an empty dashboard with a warning', () => {
    expect(parseContent('not json')).toMatchObject({ charts: [], warning: expect.stringContaining('could not be read') });
    expect(parseContent('{"charts": 3}').charts).toEqual([]);
    const mixed = parseContent(JSON.stringify({ charts: [{ type: 'radar' }, { type: 'kpi', layout: { x: 99, w: 40 } }] }));
    expect(mixed.charts).toHaveLength(1);
    expect(mixed.charts[0].layout).toMatchObject({ x: 11, w: 12, h: 4 });
    expect(mixed.warning).toContain('1 chart(s)');
  });

  it('makes duplicate chart ids unique', () => {
    const { charts } = parseContent(JSON.stringify({ charts: [{ id: 'a', type: 'kpi' }, { id: 'a', type: 'kpi' }] }));
    expect(new Set(charts.map((c) => c.id)).size).toBe(2);
  });

  it('builds the load query', () => {
    expect(toCubeQuery(emptyQuery())).toBeNull();
    expect(toCubeQuery({ ...emptyQuery(), measures: ['O.count'] })).toEqual({ limit: 1000, measures: ['O.count'] });
    expect(toCubeQuery({
      ...emptyQuery(),
      measures: ['O.count'],
      timeDimension: { dimension: 'O.createdAt', granularity: 'month', dateRange: 'Last 12 months' },
    })).toEqual({
      limit: 1000,
      measures: ['O.count'],
      timeDimensions: [{ dimension: 'O.createdAt', granularity: 'month', dateRange: 'Last 12 months' }],
      order: { 'O.createdAt': 'asc' },
    });
    expect(toCubeQuery({
      ...emptyQuery(), dimensions: ['O.status'], timeDimension: { dimension: 'O.createdAt', granularity: null, dateRange: 'All time' },
    })).toEqual({ limit: 1000, dimensions: ['O.status'] });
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
