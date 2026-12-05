import { describe, expect, it } from 'vitest';

import {
  ChartSpec, chartFields, fillText, newChart, textFields, textQueries,
} from '../pages/Explorer/dashboards';
import { addField, removeField } from '../pages/Explorer/Panes';

const kind = (f: string) => ({ 'O.total': 'measure', 'O.count': 'measure', 'O.city': 'dimension', 'O.created': 'time' } as any)[f];
const box = (text: string) => {
  const c = newChart('text', {}, []);
  return { ...c, element: { ...c.element!, text } };
};

describe('fields in a text box', () => {
  it('finds the fields written as {Cube.member}', () => {
    expect(textFields('Revenue {O.total} in {O.city}; again {O.total}, not {nope} or {}')).toEqual(['O.total', 'O.city']);
  });

  it('asks once for the measures and once for each dimension, in the box\'s period', () => {
    const chart = { ...box('{O.total} / {O.count} in {O.city} since {O.created} {O.unknown}'), time: { granularity: 'month', dateRange: 'Last 30 days', filter: 'O.created' } } as any;
    const qs = textQueries(chart, kind);
    expect(qs).toEqual([
      { fields: ['O.total', 'O.count'], query: { measures: ['O.total', 'O.count'], limit: 1, timeDimensions: [{ dimension: 'O.created', dateRange: 'Last 30 days' }] } },
      { fields: ['O.city'], query: { dimensions: ['O.city'], limit: 11, order: { 'O.city': 'asc' }, timeDimensions: [{ dimension: 'O.created', dateRange: 'Last 30 days' }] } },
      { fields: ['O.created'], query: { dimensions: ['O.created'], limit: 11, order: { 'O.created': 'asc' }, timeDimensions: [{ dimension: 'O.created', dateRange: 'Last 30 days' }] } },
    ]);
    expect(textQueries(box('plain text'), kind)).toEqual([]);
  });

  it('writes each value in place of its field: … until it arrives, — when there is none', () => {
    const values = new Map<string, string | null>([['O.total', '1,250'], ['O.city', null]]);
    expect(fillText('Total {O.total} in {O.city} by {O.count}', values)).toBe('Total 1,250 in — by …');
  });

  it('adds a field from the Data pane to the text, and removes it', () => {
    let chart: ChartSpec = box('Revenue');
    chart = addField(chart, 'O.total', 'measure');
    expect(chart.element!.text).toBe('Revenue {O.total}');
    chart = addField(chart, 'O.city', 'dimension');
    expect(chart.element!.text).toBe('Revenue {O.total} {O.city}');
    expect(chartFields(chart)).toEqual(['O.total', 'O.city']);
    chart = removeField(chart, 'O.total');
    expect(chart.element!.text).toBe('Revenue {O.city}');
    // An empty box takes the field alone.
    expect(addField(box(''), 'O.total', 'measure').element!.text).toBe('{O.total}');
  });
});
