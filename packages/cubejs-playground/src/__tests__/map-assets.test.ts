import { describe, expect, it } from 'vitest';

import { newChart, toCubeQuery } from '../pages/Explorer/dashboards';
import {
  assetIconKind, closeRing, iconLegend, mapMarks, pointFeatures,
} from '../pages/Explorer/maps';

const look = {
  kind: (f: string) => (/lat|lng/.test(f) ? 'dimension' : 'dimension') as any,
  title: (f: string) => f.split('.').pop()!,
  type: (f: string) => (/lat|lng/.test(f) ? 'number' : 'string'),
};
const chart = (wells: Record<string, string[]>) => ({ ...newChart('pointMap', {}, []), wells: { latitude: ['U.lat'], longitude: ['U.lng'], ...wells } });
const rows = [
  { 'U.name': 'P-74', 'U.kind': 'FPSO', 'U.group': 'Bacia de Santos', 'U.lat': '-24.4', 'U.lng': '-42.0' },
  { 'U.name': 'P-75', 'U.kind': 'FPSO', 'U.group': 'Bacia de Santos', 'U.lat': '-24.6', 'U.lng': '-42.2' },
  { 'U.name': 'P-51', 'U.kind': 'Semissubmersível', 'U.group': 'Bacia de Santos', 'U.lat': '-24.5', 'U.lng': '-42.1' },
  { 'U.name': 'PMXL-1', 'U.kind': 'Fixa', 'U.group': 'Mexilhão', 'U.lat': '-24.45', 'U.lng': '-44.95' },
  { 'U.name': 'Base', 'U.kind': 'Base em terra', 'U.group': '', 'U.lat': '-22.1', 'U.lng': '-41.07' },
];
const icons = chart({ icon: ['U.kind'], label: ['U.name'], cluster: ['U.group'] });

describe('asset icons on the point map', () => {
  it('reads the kind of asset from its name, in Portuguese or English', () => {
    expect(assetIconKind('FPSO')).toBe('fpso');
    expect(assetIconKind('Fixa')).toBe('fixed');
    expect(assetIconKind('Fixed platform')).toBe('fixed');
    expect(assetIconKind('Semissubmersível')).toBe('semisub');
    expect(assetIconKind('Semi-submersible')).toBe('semisub');
    expect(assetIconKind('Base em terra')).toBe('onshore');
    expect(assetIconKind('Onshore station')).toBe('onshore');
    expect(assetIconKind('Poço')).toBe('well');
    expect(assetIconKind('anything else')).toBe('pin');
    expect(assetIconKind('')).toBe('pin');
  });

  it('gives each point its icon, label and group', () => {
    const { features } = pointFeatures(rows as any, icons as any, look, ['#111'], 20);
    expect(features.features[0].properties).toMatchObject({ icon: 'fpso', category: 'FPSO', name: 'P-74', cluster: 'Bacia de Santos' });
    expect(features.features[2].properties.icon).toBe('semisub');
    expect(features.features[4].properties).toMatchObject({ icon: 'onshore', cluster: '' });
  });

  it('asks for the icon, label and group fields', () => {
    const q = toCubeQuery(icons as any, look.kind)!;
    expect(q.dimensions).toEqual(expect.arrayContaining(['U.kind', 'U.name', 'U.group']));
  });

  it('joins the points of a group into one mark with their count when merging', () => {
    const { features } = pointFeatures(rows as any, icons as any, look, ['#111'], 20);
    const marks = mapMarks(features, true);
    const santos = marks.find((m) => m.title === 'Bacia de Santos')!;
    expect(santos.count).toBe(3);
    expect(santos.icon).toBe('fpso'); // the most common
    expect(santos.indexes).toEqual([0, 1, 2]);
    expect(santos.longitude).toBeCloseTo(-42.1);
    expect(santos.latitude).toBeCloseTo(-24.5);
    // A group of one is the point itself, under its own name; no group, the point too.
    expect(marks.find((m) => m.indexes[0] === 3)).toMatchObject({ title: 'PMXL-1', count: 1, icon: 'fixed' });
    expect(marks.find((m) => m.indexes[0] === 4)).toMatchObject({ title: 'Base', count: 1 });
    expect(marks).toHaveLength(3);
  });

  it('keeps every point apart when not merging', () => {
    const { features } = pointFeatures(rows as any, icons as any, look, ['#111'], 20);
    const marks = mapMarks(features, false);
    expect(marks.map((m) => m.title)).toEqual(['P-74', 'P-75', 'P-51', 'PMXL-1', 'Base']);
    expect(marks.every((m) => m.count === 1)).toBe(true);
  });

  it('lists the kinds shown, once each, in the order they come', () => {
    const { features } = pointFeatures(rows as any, icons as any, look, ['#111'], 20);
    expect(iconLegend(features)).toEqual([
      { icon: 'fpso', name: 'FPSO' }, { icon: 'semisub', name: 'Semissubmersível' },
      { icon: 'fixed', name: 'Fixa' }, { icon: 'onshore', name: 'Base em terra' },
    ]);
    const plain = pointFeatures(rows as any, chart({}) as any, look, ['#111'], 20);
    expect(iconLegend(plain.features)).toEqual([]);
  });
});

describe('outlines', () => {
  it('closes a ring, once', () => {
    expect(closeRing([[0, 0], [1, 0], [1, 1]])).toEqual([[0, 0], [1, 0], [1, 1], [0, 0]]);
    expect(closeRing([[0, 0], [1, 0], [0, 0]])).toEqual([[0, 0], [1, 0], [0, 0]]);
    expect(closeRing([[0, 0]])).toEqual([[0, 0]]);
  });
});

describe('the room the frame leaves around the points', () => {
  it('leaves room for the icons above a point and for half a label on each side', async () => {
    const { framePadding } = await import('../pages/Explorer/maps');
    expect(framePadding(false)).toEqual({ top: 24, left: 24, right: 56, bottom: 64 });
    const p = framePadding(true);
    expect(p.top).toBeGreaterThanOrEqual(64);
    expect(p.left).toBeGreaterThanOrEqual(80);
    expect(p.right).toBeGreaterThanOrEqual(80);
    expect(p.bottom).toBeGreaterThanOrEqual(64);
  });
});

describe('a map with visuals over its left side', () => {
  it('frames its points in the part left uncovered', async () => {
    const { framePadding } = await import('../pages/Explorer/maps');
    // 30% of a 1000px map is covered: its points go right of it.
    expect(framePadding(true, 300).left).toBe(96 + 300);
    expect(framePadding(false, 300).left).toBe(24 + 300);
    expect(framePadding(true).left).toBe(96);
  });

  it('keeps the covered share in its format, 0 to 60%', async () => {
    const { parseContent } = await import('../pages/Explorer/dashboards');
    const read = (v: unknown) => parseContent(JSON.stringify({ schema: 2, charts: [{ id: 'm', visual: 'pointMap', title: '', layout: { x: 0, y: 0, w: 4, h: 4 }, wells: {}, format: { mapInsetLeft: v } }] })).charts[0].format.mapInsetLeft;
    expect(read(undefined)).toBe(0);
    expect(read(30)).toBe(30);
    expect(read(90)).toBe(60);
  });
});
