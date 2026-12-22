// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import {
  afterEach, describe, expect, it, vi,
} from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));

// eslint-disable-next-line import/first
import { newChart, parseContent } from '../pages/Explorer/dashboards';

const parseChart = (c: any) => parseContent(JSON.stringify({ schema: 2, charts: [c] })).charts[0];
// eslint-disable-next-line import/first
import { FilterProvider, useDashboardFilters } from '../pages/Explorer/filterContext';
// eslint-disable-next-line import/first
import { listItems, optionsQuery, selectionFilters } from '../pages/Explorer/filters';
// eslint-disable-next-line import/first
import type { CubeMeta } from '../pages/Explorer/meta';
// eslint-disable-next-line import/first
import { SlicerView } from '../pages/Explorer/slicers';
// eslint-disable-next-line import/first
import { LIST_FILTERS, VISUAL_BY_ID, isFilter } from '../pages/Explorer/visuals';

const CUBES: CubeMeta[] = [{
  name: 'U',
  title: 'Units',
  kind: 'cube',
  measures: [{ name: 'U.count', title: 'Count', type: 'count' }],
  dimensions: [
    { name: 'U.name', title: 'Unit', type: 'string' }, { name: 'U.field', title: 'Field', type: 'string' },
    { name: 'U.kind', title: 'Kind', type: 'string' }, { name: 'U.hdf5', title: 'HDF5', type: 'string' },
  ],
  timeDimensions: [],
}];
const ROWS = [
  { 'U.name': 'P-74', 'U.field': 'Búzios', 'U.kind': 'FPSO' },
  { 'U.name': 'P-51', 'U.field': 'Marlim Sul', 'U.kind': 'Semissubmersível' },
  { 'U.name': 'PMXL-1', 'U.field': 'Mexilhão', 'U.kind': 'Fixa' },
];
const list = (extra: any = {}) => ({
  ...newChart('slicerList', {}, []), id: 'f1', title: 'Units on the map', wells: { field: ['U.name'], details: ['U.field', 'U.kind'], icon: ['U.kind'] }, ...extra,
});

describe('list filter', () => {
  it('is a list filter: a title field, subtitle fields, an icon field and an optional amount', () => {
    expect(VISUAL_BY_ID.slicerList.wells.map((w) => [w.id, w.required ?? false])).toEqual([
      ['field', true], ['details', false], ['icon', false], ['values', false],
    ]);
    expect(LIST_FILTERS.has('slicerList')).toBe(true);
    expect(isFilter('slicerList')).toBe(true);
  });

  it('asks its title, subtitle and icon fields, by title', () => {
    expect(optionsQuery(list() as any, [], null)).toEqual({
      dimensions: ['U.name', 'U.field', 'U.kind'], order: { 'U.name': 'asc' }, limit: 500,
    });
  });

  it('filters by the item picked', () => {
    expect(selectionFilters(list() as any, { values: ['P-74'] })).toEqual([{ member: 'U.name', operator: 'equals', values: ['P-74'] }]);
  });

  it('makes one item per title, its subtitle the other fields joined', () => {
    const items = listItems([...ROWS, ROWS[0]] as any, list() as any, (_f, v) => String(v));
    expect(items).toEqual([
      { value: 'P-74', title: 'P-74', subtitle: 'Búzios · FPSO', icon: 'fpso', amount: null },
      { value: 'P-51', title: 'P-51', subtitle: 'Marlim Sul · Semissubmersível', icon: 'semisub', amount: null },
      { value: 'PMXL-1', title: 'PMXL-1', subtitle: 'Mexilhão · Fixa', icon: 'fixed', amount: null },
    ]);
  });
});

describe('toggle filter', () => {
  it('has one field and keeps the value it turns on', () => {
    expect(VISUAL_BY_ID.slicerToggle.wells.map((w) => w.id)).toEqual(['field']);
    const parsed = parseChart({ ...newChart('slicerToggle', {}, []), slicer: { toggleValue: 'sim' } } as any);
    expect(parsed!.slicer!.toggleValue).toBe('sim');
    expect(parseChart(newChart('slicerToggle', {}, []) as any)!.slicer!.toggleValue).toBe('true');
    expect(optionsQuery({ ...newChart('slicerToggle', {}, []), wells: { field: ['U.hdf5'] } } as any, [], null)).toBeNull();
  });

  it('filters by its value while on', () => {
    const t = { ...newChart('slicerToggle', {}, []), wells: { field: ['U.hdf5'] } } as any;
    expect(selectionFilters(t, { values: ['sim'] })).toEqual([{ member: 'U.hdf5', operator: 'equals', values: ['sim'] }]);
    expect(selectionFilters(t, null)).toEqual([]);
  });
});

describe('clear filters button', () => {
  it('has no field and filters nothing', () => {
    expect(VISUAL_BY_ID.slicerReset.wells).toEqual([]);
    expect(selectionFilters(newChart('slicerReset', {}, []) as any, { values: ['x'] })).toEqual([]);
  });
});

let seen: Record<string, any> = {};
function Spy() {
  seen = useDashboardFilters().selections;
  return null;
}

describe('the list, toggle and clear filters on the canvas', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  });

  async function show(charts: any[], shown: any = charts[0]) {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ data: ROWS }) })));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    await act(async () => {
      root.render(createElement(FilterProvider as any, {
        charts, basePath: '/cube', workspaceId: 'w1', cubes: CUBES,
      }, createElement(SlicerView, {
        chart: shown, basePath: '/cube', workspaceId: 'w1', cubes: CUBES,
      }), createElement(Spy)));
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }

  it('list: the count, each item with icon, title and subtitle; search narrows, a click picks', async () => {
    await show([list()]);
    expect(host.querySelector('[data-testid="slicer-list-count"]')!.textContent).toBe('3');
    const items = () => Array.from(host.querySelectorAll('[data-testid="slicer-list-item"]'));
    expect(items().map((i) => i.querySelector('[data-testid="slicer-list-title"]')!.textContent)).toEqual(['P-74', 'P-51', 'PMXL-1']);
    expect(items()[0].textContent).toContain('Búzios · FPSO');
    expect(items()[0].querySelector('svg[data-icon="fpso"]')).not.toBeNull();
    const search = host.querySelector('[data-testid="slicer-list-search"]') as HTMLInputElement;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      set.call(search, 'marlim');
      search.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(items().map((i) => i.querySelector('[data-testid="slicer-list-title"]')!.textContent)).toEqual(['P-51']);
    await act(async () => { (items()[0] as HTMLElement).click(); });
    expect(seen.f1).toEqual({ values: ['P-51'] });
    expect(items()[0].getAttribute('aria-pressed')).toBe('true');
  });

  it('toggle: off by default, a click turns its value on and off', async () => {
    const t = { ...newChart('slicerToggle', {}, []), id: 't1', title: 'Only HDF5 sets', wells: { field: ['U.hdf5'] }, slicer: { ...newChart('slicerToggle', {}, []).slicer, toggleValue: 'sim' } };
    await show([t]);
    const button = host.querySelector('[data-testid="slicer-toggle"]') as HTMLElement;
    expect(button.textContent).toContain('Only HDF5 sets');
    expect(button.getAttribute('aria-pressed')).toBe('false');
    await act(async () => { button.click(); });
    expect(seen.t1).toEqual({ values: ['sim'] });
    await act(async () => { button.click(); });
    expect(seen.t1).toBeUndefined();
  });

  it('clear: empties every filter of the dashboard, defaults included', async () => {
    const t = { ...newChart('slicerToggle', {}, []), id: 't1', wells: { field: ['U.hdf5'] }, slicer: { ...newChart('slicerToggle', {}, []).slicer, toggleValue: 'sim', defaults: { values: ['sim'] } } };
    const r = { ...newChart('slicerReset', {}, []), id: 'r1', title: 'Clear filters' };
    await show([list(), t, r], r);
    expect(seen.t1).toEqual({ values: ['sim'] });
    await act(async () => { (host.querySelector('[data-testid="slicer-reset"]') as HTMLElement).click(); });
    expect(seen.t1).toBeUndefined();
    expect(seen.f1).toBeUndefined();
  });
});
