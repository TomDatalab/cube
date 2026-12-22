import { describe, expect, it } from 'vitest';

import { MemberKind, newChart } from '../pages/Explorer/dashboards';
import {
  cartesian, hierarchy, Lookup, slices, total, waterfall,
} from '../pages/Explorer/shape';

const KINDS: Record<string, MemberKind> = { 'O.count': 'measure', 'O.total': 'measure', 'O.status': 'dimension', 'O.city': 'dimension', 'O.at': 'time' };
const look: Lookup = { kind: (f) => KINDS[f], title: (f) => f.split('.')[1], type: (f) => (KINDS[f] === 'measure' ? 'count' : 'string') };

describe('shaping rows', () => {
  it('pivots the Legend well into series', () => {
    const c = newChart('column', {}, []);
    c.wells = { axis: ['O.city'], values: ['O.count'], legend: ['O.status'] };
    const rows = [
      { 'O.city': 'Rio', 'O.status': 'paid', 'O.count': '3' },
      { 'O.city': 'Rio', 'O.status': 'open', 'O.count': '1' },
      { 'O.city': 'SP', 'O.status': 'paid', 'O.count': '5' },
    ];
    const { data, series } = cartesian(rows, c, look);
    expect(series.map((s) => s.name)).toEqual(['paid', 'open']);
    expect(data).toEqual([{ __x: 'Rio', s0: 3, s1: 1 }, { __x: 'SP', s0: 5 }]);
  });

  it('names series by measure without a legend, and buckets time by granularity', () => {
    const c = newChart('line', {}, []);
    c.wells = { axis: ['O.at'], values: ['O.count', 'O.total'] };
    const rows = [{ 'O.at.month': '2026-01-01T00:00:00.000', 'O.count': '2', 'O.total': '10.5' }];
    const { data, series } = cartesian(rows, c, look);
    expect(series.map((s) => s.name)).toEqual(['count', 'total']);
    expect(data).toEqual([{ __x: '2026-01-01', s0: 2, s1: 10.5 }]);
  });

  it('keeps the largest slices and folds the rest into Other', () => {
    const c = newChart('pie', {}, []);
    c.wells = { axis: ['O.city'], values: ['O.count'] };
    const rows = ['a', 'b', 'c', 'd'].map((city, i) => ({ 'O.city': city, 'O.count': String(i + 1) }));
    expect(slices(rows, c, look, 3)).toEqual([{ name: 'd', value: 4 }, { name: 'c', value: 3 }, { name: 'Other', value: 3 }]);
  });

  it('runs a waterfall to its total', () => {
    const c = newChart('waterfall', {}, []);
    c.wells = { axis: ['O.city'], values: ['O.total'] };
    const w = waterfall([{ 'O.city': 'a', 'O.total': '5' }, { 'O.city': 'b', 'O.total': '-2' }], c, look);
    expect(w.map((x) => x.range)).toEqual([[0, 5], [5, 3], [0, 3]]);
    expect(w.map((x) => x.up)).toEqual([true, false, true]);
  });

  it('nests a category and its details', () => {
    const c = newChart('treemap', {}, []);
    c.wells = { axis: ['O.status'], details: ['O.city'], values: ['O.count'] };
    const h = hierarchy([
      { 'O.status': 'paid', 'O.city': 'Rio', 'O.count': '2' },
      { 'O.status': 'paid', 'O.city': 'SP', 'O.count': '3' },
      { 'O.status': 'open', 'O.city': 'SP', 'O.count': '1' },
    ], c, look);
    expect(h).toEqual([
      { name: 'paid', value: 5, children: [{ name: 'SP', value: 3 }, { name: 'Rio', value: 2 }] },
      { name: 'open', value: 1, children: [{ name: 'SP', value: 1 }] },
    ]);
  });

  it('sums a card and knows when there is nothing', () => {
    expect(total([{ m: '2' }, { m: '3.5' }], 'm')).toBe(5.5);
    expect(total([{ m: null }], 'm')).toBeNull();
  });
});
