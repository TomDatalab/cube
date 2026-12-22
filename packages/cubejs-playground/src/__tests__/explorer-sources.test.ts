import { describe, expect, it } from 'vitest';

import { parseContent, serialize } from '../pages/Explorer/dashboards';
import {
  Source, guessKinds, isSourceMember, measureTitle, newSourceId, parseMember, sourceCube, sourceCubeName,
} from '../pages/Explorer/sources';
import { dashboardXml, parseDashboardXml } from '../pages/Explorer/xml';

const table: Source = {
  id: 'a1',
  name: 'Wells',
  connection: 'bossa_sfdb',
  table: 'public.wells',
  columns: [
    { name: 'bacia', kind: 'text' },
    { name: 'valor', kind: 'number' },
    { name: 'dt', kind: 'time' },
  ],
};

const statement: Source = {
  id: 'b2',
  name: 'SQL 1',
  connection: 'bossa_sfdb',
  sql: "SELECT bacia, count(*) AS n\nFROM wells\nWHERE valor < 10 AND nome <> 'A&B'\nGROUP BY bacia",
  columns: [{ name: 'bacia', kind: 'text' }, { name: 'n', kind: 'number' }],
};

describe('guessKinds', () => {
  it('reads numbers, times and text from sample rows', () => {
    const kinds = guessKinds(['n', 'when', 'name', 'mixed', 'empty'], [
      ['12000', '2024-07-16T23:16:30.000', 'Campos', '1', null],
      [3.5, '2024-07-16 23:16:31', 'Santos', 'x', null],
      [null, '2024-07-17', null, '2', null],
      ['-1e3', null, 'Foz', null, null],
    ]);
    expect(kinds).toEqual(['number', 'time', 'text', 'text', 'text']);
  });
});

describe('a source as a cube', () => {
  it('names its fields and measures', () => {
    const cube = sourceCube(table);
    expect(cube.name).toBe(sourceCubeName('a1'));
    expect(cube.name).toBe('src_a1');
    expect(cube.kind).toBe('source');
    expect(cube.title).toBe('Wells');
    expect(cube.dimensions.map((d) => d.name)).toEqual(['src_a1.bacia', 'src_a1.valor']);
    expect(cube.timeDimensions.map((d) => d.name)).toEqual(['src_a1.dt']);
    expect(cube.measures.map((m) => [m.name, m.title])).toEqual([
      ['src_a1.__count', 'Count of rows'],
      ['src_a1.valor__sum', 'Sum of valor'],
      ['src_a1.valor__avg', 'Average of valor'],
      ['src_a1.valor__min', 'Min of valor'],
      ['src_a1.valor__max', 'Max of valor'],
      ['src_a1.valor__count', 'Count of valor'],
      ['src_a1.valor__count_distinct', 'Distinct count of valor'],
    ]);
    expect(cube.dimensions[1].type).toBe('number');
  });

  it('titles every aggregation', () => {
    expect(['sum', 'avg', 'min', 'max', 'count', 'count_distinct'].map((a) => measureTitle('x', a as any))).toEqual([
      'Sum of x', 'Average of x', 'Min of x', 'Max of x', 'Count of x', 'Distinct count of x',
    ]);
  });

  it('reads member names back', () => {
    expect(parseMember('src_a1.valor__avg')).toEqual({ sourceId: 'a1', column: 'valor', agg: 'avg', count: false });
    expect(parseMember('src_a1.valor__count_distinct')).toEqual({ sourceId: 'a1', column: 'valor', agg: 'count_distinct', count: false });
    expect(parseMember('src_a1.__count')).toEqual({ sourceId: 'a1', column: null, agg: null, count: true });
    expect(parseMember('src_a1.bacia')).toEqual({ sourceId: 'a1', column: 'bacia', agg: null, count: false });
    expect(parseMember('src_a1.dt.month')).toEqual({ sourceId: 'a1', column: 'dt', agg: null, count: false });
    expect(parseMember('Orders.count')).toBeNull();
    expect(isSourceMember('src_a1.bacia')).toBe(true);
    expect(isSourceMember('Orders.status')).toBe(false);
  });

  it('makes ids no other source has', () => {
    const ids = new Set<string>();
    const sources: Source[] = [];
    for (let i = 0; i < 20; i += 1) {
      const id = newSourceId(sources);
      expect(ids.has(id)).toBe(false);
      ids.add(id);
      sources.push({ ...table, id });
    }
  });
});

describe('saving sources', () => {
  it('old_dashboards_have_no_sources', () => {
    expect(parseContent('{"charts":[]}').settings.sources).toEqual([]);
    expect(parseContent('{"charts":[],"settings":{"sync":false}}').settings).toEqual({ sync: false, sources: [], layout: 'grid' });
  });

  it('keeps table and SQL sources through save and load', () => {
    const text = serialize([], { sync: true, sources: [table, statement] });
    expect(parseContent(text).settings.sources).toEqual([table, statement]);
  });

  it('leaves out a source it cannot read, with a warning', () => {
    const text = JSON.stringify({ charts: [], settings: { sync: true, sources: [table, { id: 'x' }] } });
    const parsed = parseContent(text);
    expect(parsed.settings.sources).toEqual([table]);
    expect(parsed.warning).toMatch(/source/);
  });

  it('keeps sources through XML', () => {
    const xml = dashboardXml({ name: 'D', charts: [], settings: { sync: true, sources: [table, statement] } });
    const back = parseDashboardXml(xml);
    expect(back.settings.sources).toEqual([table, statement]);
  });
});

describe('sourceMeasureKey', () => {
  it('changes only when the source measures in use change', async () => {
    const { sourceMeasureKey } = await import('../pages/Explorer/sources');
    const a = { wells: { values: ['src_a1.valor__avg', 'Orders.count'], axis: ['src_a1.bacia'] } } as any;
    const moved = { ...a, layout: { x: 5 }, title: 'other' };
    expect(sourceMeasureKey([a])).toBe(sourceMeasureKey([moved]));
    expect(sourceMeasureKey([a])).not.toBe(sourceMeasureKey([{ wells: { values: ['src_a1.valor__max'] } } as any]));
    expect(sourceMeasureKey([{ wells: { values: ['Orders.count'] } } as any])).toBe('');
  });
});
