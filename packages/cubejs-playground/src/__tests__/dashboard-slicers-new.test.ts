import { describe, expect, it } from 'vitest';

import { newChart } from '../pages/Explorer/dashboards';
import {
  barRows, optionsQuery, selectionFilters, stepDay,
} from '../pages/Explorer/filters';
import { LIST_FILTERS, VISUAL_BY_ID } from '../pages/Explorer/visuals';

const slicer = (visual: any, wells: any, id = 'f1') => ({ ...newChart(visual, {}, []), id, wells });

describe('bar filter', () => {
  it('is a list filter with a field and a measure', () => {
    const spec = VISUAL_BY_ID.slicerBars;
    expect(spec.wells.map((w) => [w.id, w.accepts, w.required ?? false])).toEqual([['field', 'dimension', true], ['values', 'measure', true]]);
    expect(LIST_FILTERS.has('slicerBars')).toBe(true);
  });

  it('asks the values with the measure, largest first', () => {
    const f = slicer('slicerBars', { field: ['Units.basin'], values: ['Units.count'] });
    expect(optionsQuery(f, [], null)).toEqual({
      dimensions: ['Units.basin'], measures: ['Units.count'], order: { 'Units.count': 'desc' }, limit: 500,
    });
  });

  it('filters by the values picked, like buttons', () => {
    const f = slicer('slicerBars', { field: ['Units.basin'], values: ['Units.count'] });
    expect(selectionFilters(f, { values: ['Santos'] })).toEqual([{ member: 'Units.basin', operator: 'equals', values: ['Santos'] }]);
  });

  it('draws each value as a share of the largest', () => {
    const rows = [{ 'U.b': 'Santos', 'U.n': '29' }, { 'U.b': 'Campos', 'U.n': 19 }, { 'U.b': null, 'U.n': 3 }, { 'U.b': 'Onshore', 'U.n': null }];
    expect(barRows(rows, 'U.b', 'U.n', (v) => String(v).toUpperCase())).toEqual([
      { value: 'Santos', label: 'SANTOS', amount: 29, share: 1 },
      { value: 'Campos', label: 'CAMPOS', amount: 19, share: 19 / 29 },
      { value: 'Onshore', label: 'ONSHORE', amount: 0, share: 0 },
    ]);
    expect(barRows([], 'U.b', 'U.n', String)).toEqual([]);
  });
});

describe('buttons with counts', () => {
  it('take an optional measure, shown beside each value', () => {
    const spec = VISUAL_BY_ID.slicerButtons;
    expect(spec.wells.map((w) => [w.id, w.accepts, w.required ?? false])).toEqual([['field', 'dimension', true], ['values', 'measure', false]]);
    const f = slicer('slicerButtons', { field: ['Units.basin'], values: ['Units.count'] });
    expect(optionsQuery(f, [], null)).toEqual({
      dimensions: ['Units.basin'], measures: ['Units.count'], order: { 'Units.basin': 'asc' }, limit: 500,
    });
    const plain = slicer('slicerButtons', { field: ['Units.basin'] });
    expect(optionsQuery(plain, [], null)).toEqual({ dimensions: ['Units.basin'], order: { 'Units.basin': 'asc' }, limit: 500 });
  });
});

describe('date stepper', () => {
  it('moves a day at a time, across months and years', () => {
    expect(stepDay('2026-12-19', 1)).toBe('2026-12-20');
    expect(stepDay('2026-12-31', 1)).toBe('2027-01-01');
    expect(stepDay('2026-03-01', -1)).toBe('2026-02-28');
    expect(stepDay('2024-03-01', -1)).toBe('2024-02-29');
  });
});

describe('slicer options are saved', () => {
  it('keeps the segmented style and the date stepper; old dashboards get the defaults', async () => {
    const { parseContent, serialize } = await import('../pages/Explorer/dashboards');
    const b = slicer('slicerButtons', { field: ['U.b'] }, 'b1');
    expect(b.slicer!.style).toBe('chips');
    const d = slicer('slicerDate', { field: ['U.at'] }, 'd1');
    expect(d.slicer!.stepper).toBe(false);
    const saved = serialize([
      { ...b, slicer: { ...b.slicer!, style: 'segmented' } },
      { ...d, slicer: { ...d.slicer!, stepper: true } },
    ]);
    const back = parseContent(saved).charts;
    expect(back[0].slicer!.style).toBe('segmented');
    expect(back[1].slicer!.stepper).toBe(true);
    const old = JSON.parse(saved);
    delete old.charts[0].slicer.style;
    expect(parseContent(JSON.stringify(old)).charts[0].slicer!.style).toBe('chips');
  });
});
