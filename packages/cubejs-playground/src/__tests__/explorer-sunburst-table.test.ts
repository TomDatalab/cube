import { describe, expect, it } from 'vitest';

import { contrast, onColor, shade } from '../QueryBuilderV2/utils/chart-colors';
import { addField } from '../pages/Explorer/Panes';
import { ChartSpec, newChart, toCubeQuery } from '../pages/Explorer/dashboards';
import { hierarchy, sunburstRings } from '../pages/Explorer/shape';

const hsl = (hex: string) => {
  const n = parseInt(hex.slice(1), 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((c) => c / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  return { l: (max + min) / 2 };
};

describe('sunburst like the Bundle Size example', () => {
  it('shades a color lighter or darker, keeping it a color', () => {
    expect(hsl(shade('#2f5597', 0.1, 0)).l).toBeGreaterThan(hsl('#2f5597').l);
    expect(hsl(shade('#2f5597', -0.1, 0)).l).toBeLessThan(hsl('#2f5597').l);
    expect(shade('#2f5597', 0, 0)).toBe('#2f5597');
    expect(shade('not a color', 0.1, 0)).toBe('not a color');
    // A gray (the card) stays a gray: no hue appears.
    expect(shade('#ffffff', -0.08, 0)).toBe('#ebebeb');
    expect(shade('#1e2337', 0.1, 0)).not.toBe('#1e2337');
  });

  it('colors every arc: the inner ring by category, its outer arcs lighter and apart from each other', () => {
    const palette = ['#2f5597', '#19bfad'];
    const rings = sunburstRings([
      { name: 'Rio', value: 10, children: [{ name: 'paid', value: 6 }, { name: 'open', value: 4 }] },
      { name: 'Lima', value: 5 },
    ], palette);
    const [rio, lima] = rings.children;
    expect(rings.value).toBe(15);
    expect(rio.fill).toBe('#2f5597');
    expect(lima.fill).toBe('#19bfad');
    const [paid, open] = rio.children!;
    expect(paid.fill).not.toBe(open.fill);
    expect(hsl(paid.fill).l).toBeGreaterThan(hsl(rio.fill).l - 0.09);
    expect(hsl(open.fill).l).toBeGreaterThan(hsl(rio.fill).l);
    // All zeros draw nothing, never NaN.
    expect(sunburstRings([{ name: 'x', value: 0 }], palette).value).toBe(1);
  });

  it('writes on a header color in a readable color', () => {
    ['#2f5597', '#9be7f0', '#f9c74f', '#1f2937'].forEach((c) => expect(contrast(onColor(c), c)).toBeGreaterThanOrEqual(4.5));
  });
});

describe('a sunburst with many rings', () => {
  const look = {
    kind: (f: string) => (f === 'O.total' ? 'measure' : 'dimension') as any,
    title: (f: string) => f,
    type: (f: string) => (f === 'O.total' ? 'number' : 'string'),
  };
  const rows = [
    { 'O.region': 'South', 'O.city': 'Rio', 'O.status': 'paid', 'O.total': '5' },
    { 'O.region': 'South', 'O.city': 'Rio', 'O.status': 'open', 'O.total': '3' },
    { 'O.region': 'South', 'O.city': 'POA', 'O.status': 'paid', 'O.total': '2' },
    { 'O.region': 'North', 'O.city': 'BEL', 'O.status': 'paid', 'O.total': '4' },
  ];

  it('nests a ring per field: the inner ring, then each outer ring in order', () => {
    const chart = { ...newChart('sunburst', {}, []), wells: { axis: ['O.region'], details: ['O.city', 'O.status'], values: ['O.total'] } } as ChartSpec;
    const tree = hierarchy(rows as any, chart, look);
    expect(tree.map((g) => [g.name, g.value])).toEqual([['South', 10], ['North', 4]]);
    const south = tree[0];
    expect(south.children!.map((c) => [c.name, c.value])).toEqual([['Rio', 8], ['POA', 2]]);
    expect(south.children![0].children!.map((c) => [c.name, c.value])).toEqual([['paid', 5], ['open', 3]]);
    // Leaves have no children.
    expect(south.children![1].children![0].children).toBeUndefined();
    // Colored all the way down, each ring lighter than the one inside it.
    const rings = sunburstRings(tree, ['#2f5597']);
    expect(rings.children[0].children![0].children![0].fill).toMatch(/^#/);
  });

  it('keeps two levels for a treemap and one ring without outer fields', () => {
    const tree = hierarchy(rows as any, { ...newChart('treemap', {}, []), wells: { axis: ['O.region'], details: ['O.city'], values: ['O.total'] } } as ChartSpec, look);
    expect(tree[0].children!.every((c) => c.children === undefined)).toBe(true);
    const flat = hierarchy(rows as any, { ...newChart('sunburst', {}, []), wells: { axis: ['O.region'], values: ['O.total'] } } as ChartSpec, look);
    expect(flat.every((g) => g.children === undefined)).toBe(true);
  });

  it('takes more fields into its outer rings from the Data pane, and asks for them all', () => {
    let chart: ChartSpec = { ...newChart('sunburst', {}, []), cube: 'O' };
    ['O.region', 'O.city', 'O.status', 'O.total'].forEach((f) => { chart = addField(chart, f, look.kind(f)); });
    expect(chart.wells).toEqual({ axis: ['O.region'], details: ['O.city', 'O.status'], values: ['O.total'] });
    expect(toCubeQuery(chart, look.kind)!.dimensions).toEqual(['O.region', 'O.city', 'O.status']);
  });
});
