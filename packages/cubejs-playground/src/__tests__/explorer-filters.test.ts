import { describe, expect, it } from 'vitest';

import { newChart, toCubeQuery } from '../pages/Explorer/dashboards';
import {
  activeFilters, applyFilters, boundsQueries, joinKey, joinsToCheck, probeQuery, buildTree, nodeState, optionsQuery, periodRange, reachCount, selectionFilters,
  toggleNode,
} from '../pages/Explorer/filters';

const kind = (f: string) => (/count|total/.test(f) ? 'measure' : /_at$|data/.test(f) ? 'time' : 'dimension') as any;
const cubes = [
  { name: 'E', component: 3 }, { name: 'R', component: 3 }, { name: 'P', component: 3 }, { name: 'L' }, { name: 'V' },
] as any;
const slicer = (visual: any, wells: any, id = 'f1') => ({ ...newChart(visual, {}, []), id, wells });

describe('a selection as Cube filters', () => {
  it('lists values for dropdowns and buttons, nothing when empty', () => {
    const f = slicer('slicerDropdown', { field: ['R.basin'] });
    expect(selectionFilters(f, { values: ['Santos', 'Campos'] })).toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos', 'Campos'] }]);
    expect(selectionFilters(f, { values: [] })).toEqual([]);
    expect(selectionFilters(f, undefined)).toEqual([]);
  });

  it('turns tree paths into one equals per whole top level, and and-ed paths below', () => {
    const f = slicer('slicerTree', { levels: ['R.basin', 'R.route'] });
    expect(selectionFilters(f, { paths: [['Santos']] })).toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos'] }]);
    expect(selectionFilters(f, { paths: [['Santos'], ['Campos', 'C-1'], ['Campos', 'C-2']] })).toEqual([{
      or: [
        { member: 'R.basin', operator: 'equals', values: ['Santos'] },
        { and: [{ member: 'R.basin', operator: 'equals', values: ['Campos'] }, { member: 'R.route', operator: 'equals', values: ['C-1'] }] },
        { and: [{ member: 'R.basin', operator: 'equals', values: ['Campos'] }, { member: 'R.route', operator: 'equals', values: ['C-2'] }] },
      ],
    }]);
  });

  it('filters days, ranges, periods, numbers and text', () => {
    const today = new Date(2026, 11, 4, 15, 0);
    expect(selectionFilters(slicer('slicerDate', { field: ['E.at'] }), { from: '2026-12-01' }))
      .toEqual([{ member: 'E.at', operator: 'inDateRange', values: ['2026-12-01', '2026-12-01'] }]);
    expect(selectionFilters(slicer('slicerDateRange', { field: ['E.at'] }), { from: '2026-11-01', to: null }))
      .toEqual([{ member: 'E.at', operator: 'afterOrOnDate', values: ['2026-11-01'] }]);
    expect(selectionFilters(slicer('slicerDateRange', { field: ['E.at'] }), { from: '2026-11-01', to: '2026-11-30' }))
      .toEqual([{ member: 'E.at', operator: 'inDateRange', values: ['2026-11-01', '2026-11-30'] }]);
    expect(selectionFilters(slicer('slicerPeriod', { field: ['E.at'] }), { preset: 'Last 7 days' }, today))
      .toEqual([{ member: 'E.at', operator: 'inDateRange', values: ['2026-11-28', '2026-12-04'] }]);
    expect(selectionFilters(slicer('slicerPeriod', { field: ['E.at'] }), { preset: 'All time' }, today)).toEqual([]);
    expect(selectionFilters(slicer('slicerSlider', { field: ['E.km'] }), { from: '10', to: '90' })).toEqual([
      { member: 'E.km', operator: 'gte', values: ['10'] }, { member: 'E.km', operator: 'lte', values: ['90'] },
    ]);
    expect(selectionFilters(slicer('slicerSearch', { field: ['E.kind'] }), { text: '  baleia ' }))
      .toEqual([{ member: 'E.kind', operator: 'contains', values: ['baleia'] }]);
    expect(selectionFilters(slicer('slicerSearch', { field: ['E.kind'] }), { text: '  ' })).toEqual([]);
  });

  it('computes the periods in local days', () => {
    const today = new Date(2026, 11, 4, 23, 30);
    expect(periodRange('Today', today)).toEqual(['2026-12-04', '2026-12-04']);
    expect(periodRange('Last 30 days', today)).toEqual(['2026-11-05', '2026-12-04']);
    expect(periodRange('Last 12 months', today)).toEqual(['2025-12-05', '2026-12-04']);
    expect(periodRange('This year', today)).toEqual(['2026-01-01', '2026-12-31']);
    expect(periodRange('All time', today)).toBeNull();
  });
});

describe('which queries a filter reaches', () => {
  const charts = [
    slicer('slicerButtons', { field: ['R.basin'] }, 'f1'),
    slicer('slicerSearch', { field: ['L.name'] }, 'f2'),
    { ...newChart('column', {}, []), id: 'c1', wells: { axis: ['E.kind'], values: ['E.count'] } },
  ];
  const active = activeFilters(charts as any, { f1: { values: ['Santos'] }, f2: { text: 'Macaé' } });

  it('adds a filter to queries on its cube or a cube joined to it, and leaves the rest', () => {
    const q = toCubeQuery(charts[2] as any, kind)!;
    expect(applyFilters(q, active, cubes).filters).toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos'] }]);
    expect(applyFilters({ dimensions: ['L.name'] }, active, cubes).filters).toEqual([{ member: 'L.name', operator: 'contains', values: ['Macaé'] }]);
    // A view (no join information) is reached only by its own fields.
    expect(applyFilters({ dimensions: ['V.x'] }, active, cubes)).toEqual({ dimensions: ['V.x'] });
    // Its own filters are kept.
    const own = { dimensions: ['E.kind'], filters: [{ member: 'E.kind', operator: 'set' }] };
    expect(applyFilters(own, active, cubes).filters).toHaveLength(2);
  });

  it('leaves out a filter when asked (its own options), and counts the visuals out of reach', () => {
    expect(applyFilters({ dimensions: ['R.basin'] }, active, cubes, 'f1')).toEqual({ dimensions: ['R.basin'] });
    expect(reachCount(charts[1] as any, charts as any, cubes, kind)).toEqual({ reached: 0, missed: 1 });
    expect(reachCount(charts[0] as any, charts as any, cubes, kind)).toEqual({ reached: 1, missed: 0 });
  });

  it('asks for the options of a filter with the others applied, and for a slider its bounds', () => {
    expect(optionsQuery(charts[0] as any, [], cubes)).toEqual({ dimensions: ['R.basin'], order: { 'R.basin': 'asc' }, limit: 500 });
    const q = optionsQuery({ ...charts[0], id: 'other' } as any, active, cubes)!;
    expect(q.filters).toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos'] }]);
    expect(optionsQuery(slicer('slicerDate', { field: ['E.at'] }) as any, [], cubes)).toBeNull();
    const [lo, hi] = boundsQueries(slicer('slicerSlider', { field: ['E.km'] }) as any, [], cubes)!;
    expect(lo).toEqual({ dimensions: ['E.km'], order: { 'E.km': 'asc' }, limit: 1, filters: [{ member: 'E.km', operator: 'set' }] });
    expect(hi.order).toEqual({ 'E.km': 'desc' });
  });
});

describe('the tree', () => {
  const rows = [
    { 'R.basin': 'Santos', 'R.route': 'S-1' }, { 'R.basin': 'Santos', 'R.route': 'S-2' },
    { 'R.basin': 'Campos', 'R.route': 'C-1' }, { 'R.basin': null, 'R.route': 'X' },
  ];
  const tree = buildTree(rows as any, ['R.basin', 'R.route']);

  it('nests the rows by level, leaving out empty values', () => {
    expect(tree.map((n) => n.name)).toEqual(['Santos', 'Campos']);
    expect(tree[0].children.map((n) => n.path)).toEqual([['Santos', 'S-1'], ['Santos', 'S-2']]);
  });

  it('checks a parent for all its children, and splits it when one is unchecked', () => {
    let paths = toggleNode([], tree[0], tree);
    expect(paths).toEqual([['Santos']]);
    expect(nodeState(paths, tree[0].children[1])).toBe('on');
    paths = toggleNode(paths, tree[0].children[1], tree);
    expect(paths).toEqual([['Santos', 'S-1']]);
    expect(nodeState(paths, tree[0])).toBe('some');
    // Checking the last child folds them back into the parent.
    paths = toggleNode(paths, tree[0].children[1], tree);
    expect(paths).toEqual([['Santos']]);
    expect(nodeState(toggleNode(paths, tree[0], tree), tree[0])).toBe('off');
  });
});

describe('joins with a direction', () => {
  // Events and points both join routes, but points cannot reach events.
  const active = activeFilters([
    slicer('slicerDropdown', { field: ['E.kind'] }, 'fe'), slicer('slicerDropdown', { field: ['R.basin'] }, 'fr'),
  ] as any, { fe: { values: ['whale'] }, fr: { values: ['Santos'] } });

  it('asks the server only about filters on another cube of the same join group', () => {
    expect(joinsToCheck({ dimensions: ['P.lat'] }, active, cubes)).toEqual([
      { cubes: ['P'], cube: 'E', member: 'E.kind' }, { cubes: ['P'], cube: 'R', member: 'R.basin' },
    ]);
    expect(joinsToCheck({ dimensions: ['E.kind'] }, active, cubes)).toEqual([{ cubes: ['E'], cube: 'R', member: 'R.basin' }]);
    expect(joinsToCheck({ dimensions: ['L.name'] }, active, cubes)).toEqual([]);
  });

  it('probes with one row of the query\'s cubes and the filter\'s field set', () => {
    const memberOf = (c: string) => (c === 'P' ? { name: 'P.lat', measure: false } : c === 'X' ? { name: 'X.count', measure: true } : undefined);
    expect(probeQuery(['P', 'X'], 'E.kind', memberOf)).toEqual({
      dimensions: ['P.lat'], measures: ['X.count'], filters: [{ member: 'E.kind', operator: 'set' }], limit: 1,
    });
    expect(probeQuery(['Q'], 'E.kind', memberOf)).toBeNull();
    expect(joinKey(['R', 'E'], 'P')).toBe(joinKey(['E', 'R'], 'P'));
  });

  it('applies only the filters whose join the server confirmed', () => {
    const joined = (qc: string[], cube: string) => cube === 'R';
    expect(applyFilters({ dimensions: ['P.lat'] }, active, cubes, undefined, joined).filters)
      .toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos'] }]);
  });
});

describe('matching fields by name', () => {
  const meta = [
    { name: 'R', component: 3, dimensions: [{ name: 'R.basin' }, { name: 'R.name' }] },
    { name: 'P', component: 3, dimensions: [{ name: 'P.basin' }] },
    { name: 'F', component: 3, dimensions: [{ name: 'F.basin' }, { name: 'F.kind' }] },
    { name: 'L', dimensions: [{ name: 'L.basin' }, { name: 'L.name' }] },
  ] as any;
  const basin = { ...slicer('slicerButtons', { field: ['R.basin'] }, 'fb'), slicer: { byName: true } };
  const tree = { ...slicer('slicerTree', { levels: ['R.basin', 'R.name'] }, 'ft'), slicer: { byName: true } };

  it('filters a query that cannot join the field on its own field of the same name', () => {
    const active = activeFilters([basin] as any, { fb: { values: ['Santos'] } });
    expect(applyFilters({ dimensions: ['F.kind'] }, active, meta, undefined, () => false).filters)
      .toEqual([{ member: 'F.basin', operator: 'equals', values: ['Santos'] }]);
    expect(applyFilters({ dimensions: ['L.name'] }, active, meta).filters)
      .toEqual([{ member: 'L.basin', operator: 'equals', values: ['Santos'] }]);
    // A join wins over the name.
    expect(applyFilters({ dimensions: ['P.basin'] }, active, meta, undefined, () => true).filters)
      .toEqual([{ member: 'R.basin', operator: 'equals', values: ['Santos'] }]);
  });

  it('only when asked, and only when every field of the selection has its namesake', () => {
    const off = activeFilters([{ ...basin, slicer: { byName: false } }] as any, { fb: { values: ['Santos'] } });
    expect(applyFilters({ dimensions: ['L.name'] }, off, meta).filters).toBeUndefined();
    const deep = activeFilters([tree] as any, { ft: { paths: [['Santos', 'S-1']] } });
    // L has both names: it is filtered; F has no `name`: it is left as it is.
    expect(applyFilters({ dimensions: ['L.name'] }, deep, meta).filters).toHaveLength(1);
    expect(applyFilters({ dimensions: ['F.kind'] }, deep, meta, undefined, () => false).filters).toBeUndefined();
  });
});

describe('the visuals a filter applies to', () => {
  const charts = [
    { ...slicer('slicerButtons', { field: ['R.basin'] }, 'fb'), slicer: { targets: ['c1'] } },
    { ...newChart('column', {}, []), id: 'c1', wells: { axis: ['E.kind'], values: ['E.count'] } },
    { ...newChart('column', {}, []), id: 'c2', wells: { axis: ['E.kind'], values: ['E.count'] } },
  ];
  const active = activeFilters(charts as any, { fb: { values: ['Santos'] } });

  it('narrows only the visuals it was given', () => {
    expect(active[0].targets).toEqual(['c1']);
    expect(applyFilters({ dimensions: ['E.kind'] }, active, cubes, undefined, undefined, 'c1').filters).toHaveLength(1);
    expect(applyFilters({ dimensions: ['E.kind'] }, active, cubes, undefined, undefined, 'c2').filters).toBeUndefined();
    expect(joinsToCheck({ dimensions: ['E.kind'] }, active, cubes, undefined, 'c2')).toEqual([]);
    expect(reachCount(charts[0] as any, charts as any, cubes, kind)).toEqual({ reached: 1, missed: 0 });
  });

  it('narrows every visual that joins its field while the list is empty', () => {
    const all = activeFilters([{ ...charts[0], slicer: { targets: [] } }] as any, { fb: { values: ['Santos'] } });
    expect(all[0].targets).toBeUndefined();
    expect(applyFilters({ dimensions: ['E.kind'] }, all, cubes, undefined, undefined, 'c2').filters).toHaveLength(1);
  });
});
