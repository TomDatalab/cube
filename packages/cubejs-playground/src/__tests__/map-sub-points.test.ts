import { describe, expect, it } from 'vitest';

import { newChart, parseContent, subQuery, toCubeQuery } from '../pages/Explorer/dashboards';
import { frameWithSubs, showSubPoints, subLinks, subPoints } from '../pages/Explorer/maps';
import { VISUAL_BY_ID } from '../pages/Explorer/visuals';

const kind = () => 'dimension' as any;
const look = { kind, title: (f: string) => f.split('.').pop()!, type: (f: string) => (/lat|lng/.test(f) ? 'number' : 'string') };
const chart = {
  ...newChart('pointMap', {}, []),
  wells: {
    latitude: ['U.lat'], longitude: ['U.lng'], icon: ['U.kind'], label: ['U.name'],
    subLatitude: ['W.lat'], subLongitude: ['W.lng'], subLabel: ['W.name'], subIcon: ['W.kind'], subParent: ['W.unit'],
  },
};

describe('a point map\'s secondary points (e.g. the wells of each unit)', () => {
  it('has wells for their latitude, longitude, label, icon and the main point each belongs to', () => {
    const ids = VISUAL_BY_ID.pointMap.wells.map((w) => w.id);
    expect(ids).toEqual(expect.arrayContaining(['subLatitude', 'subLongitude', 'subLabel', 'subIcon', 'subParent']));
  });

  it('asks them in a query of their own, not in the main one', () => {
    const main = toCubeQuery(chart as any, kind)!;
    expect(main.dimensions).not.toContain('W.lat');
    expect(main.dimensions).not.toContain('W.unit');
    expect(subQuery(chart as any, kind)).toEqual({
      dimensions: ['W.lat', 'W.lng', 'W.name', 'W.kind', 'W.unit'], limit: 50000,
    });
    expect(subQuery({ ...chart, wells: { ...chart.wells, subLatitude: [] } } as any, kind)).toBeNull();
  });

  it('reads each point with its icon and the main point it hangs from', () => {
    const rows = [
      { 'W.lat': '-24.6', 'W.lng': '-42.5', 'W.name': 'PO-7401', 'W.kind': 'Poço', 'W.unit': 'P-74' },
      { 'W.lat': 'x', 'W.lng': '-42.5', 'W.name': 'bad', 'W.kind': 'Poço', 'W.unit': 'P-74' },
    ];
    expect(subPoints(rows as any, chart as any, look as any)).toEqual([
      { name: 'PO-7401', icon: 'well', latitude: -24.6, longitude: -42.5, parent: 'P-74' },
    ]);
  });

  it('links each to its main point by the main point\'s label; one with no main point stands alone', () => {
    const mains = [{ name: 'P-74', longitude: -42.4, latitude: -24.65 }];
    const subs = [
      { name: 'PO-7401', icon: 'well' as const, latitude: -24.6, longitude: -42.5, parent: 'P-74' },
      { name: 'PO-9901', icon: 'well' as const, latitude: -22, longitude: -40, parent: 'P-99' },
    ];
    expect(subLinks(subs, mains)).toEqual([{ name: 'PO-7401', coordinates: [[-42.4, -24.65], [-42.5, -24.6]] }]);
  });

  it('shows them from a zoom on, or when the map holds a few main points (a selection)', () => {
    expect(showSubPoints(10, 9, 40)).toBe(true);
    expect(showSubPoints(6, 9, 40)).toBe(false);
    expect(showSubPoints(6, 9, 1)).toBe(true);
    expect(showSubPoints(6, 9, 0)).toBe(false);
  });

  it('keeps the zoom they show from in the format, 9 by default', () => {
    const read = (v: unknown) => parseContent(JSON.stringify({ schema: 2, charts: [{ id: 'm', visual: 'pointMap', title: '', layout: { x: 0, y: 0, w: 4, h: 4 }, wells: {}, format: { subZoom: v } }] })).charts[0].format.subZoom;
    expect(read(undefined)).toBe(9);
    expect(read(11)).toBe(11);
  });

  it('frames a selected main point with its secondary points, and many main points alone', () => {
    const subs = [{ name: 'a', icon: 'well' as const, latitude: -24.7, longitude: -42.6, parent: 'P' }, { name: 'b', icon: 'well' as const, latitude: -24.5, longitude: -42.3, parent: 'P' }];
    const one: [[number, number], [number, number]] = [[-42.4, -24.6], [-42.4, -24.6]];
    expect(frameWithSubs(one, subs, 1)).toEqual([[-42.6, -24.7], [-42.3, -24.5]]);
    expect(frameWithSubs(one, subs, 20)).toBe(one);
    expect(frameWithSubs(null, subs, 0)).toBeNull();
  });
});

describe('the field areas of a map', () => {
  it('keeps how filled they are (0 to 100%), lightly by default', () => {
    const read = (v: unknown) => parseContent(JSON.stringify({ schema: 2, charts: [{ id: 'm', visual: 'pointMap', title: '', layout: { x: 0, y: 0, w: 4, h: 4 }, wells: {}, format: { outlineFill: v } }] })).charts[0].format.outlineFill;
    expect(read(undefined)).toBe(8);
    expect(read(55)).toBe(55);
    expect(read(140)).toBe(100);
  });
});
