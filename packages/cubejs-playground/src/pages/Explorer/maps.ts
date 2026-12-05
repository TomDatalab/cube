// Rows of `/load` shaped for the map visuals (mapcn on MapLibre): a filled map's countries or
// Brazilian states with their values and colors, a point map's circles.

import type { Feature, FeatureCollection, Geometry, Point } from 'geojson';

import { shade } from '../../QueryBuilderV2/utils/chart-colors';
import { formatValue, Row } from '../Schema/preview';
import { ChartSpec, ChartFormat, rowKey } from './dashboards';
import type { Lookup } from './shape';

export type AreaProps = { id: string; name: string; names: string[]; region?: string };
export type Areas = FeatureCollection<Geometry, AreaProps>;
export type Boundaries = { world: Areas; brazil: Areas };

/** A name to match: no accents, lower case, single spaces (hyphens too). */
export function normalizeName(text: string): string {
  return text.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/[-_]/g, ' ').replace(/\s+/g, ' ').trim();
}

const num = (v: unknown): number | null => {
  if (v === null || v === undefined || v === '') return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
};

/** A value's color between `base` lightened (the least) and `base` itself (the most). */
export function rampColor(value: number, min: number, max: number, base: string): string {
  const t = max > min ? (value - min) / (max - min) : 1;
  const light = 1 - Math.min(1, Math.max(0, t));
  return shade(base, light * 0.38, -light * 0.25);
}

// The areas each name stands for: every name of every area, and for Brazil its macro-regions.
function index(areas: Areas, withRegions: boolean): Map<string, string[]> {
  const out = new Map<string, string[]>();
  const add = (name: string, id: string) => {
    const k = normalizeName(name);
    out.set(k, [...(out.get(k) ?? []), id]);
  };
  areas.features.forEach((f) => {
    f.properties.names.forEach((n) => add(n, f.properties.id));
    if (withRegions && f.properties.region) add(f.properties.region, f.properties.id);
  });
  out.forEach((ids, k) => out.set(k, [...new Set(ids)]));
  return out;
}

export type FilledMap = {
  scope: 'world' | 'brazil';
  // Every area, with `value` (null without data), `label` (the name in the data) and `fill`.
  features: FeatureCollection<Geometry, AreaProps & { value: number | null; label: string; fill: string; text: string }>;
  // The names in the data no area matched.
  unmatched: string[];
};

/** The filled map: each row's value on the area(s) its location names, in the world or in Brazil
 * (`auto`: Brazil when more names match its states and regions than countries). */
export function filledFeatures(
  rows: Row[], chart: ChartSpec, look: Lookup, boundaries: Boundaries, region: ChartFormat['mapRegion'], base: string, empty: string,
): FilledMap {
  const location = chart.wells.axis?.[0];
  const measure = chart.wells.values?.[0];
  const lk = location ? rowKey(location, look.kind(location), chart) : null;
  const totals = new Map<string, number>();
  rows.forEach((r) => {
    const name = lk ? String(r[lk] ?? '').trim() : '';
    if (!name) return;
    totals.set(name, (totals.get(name) ?? 0) + (num(measure ? r[measure] : null) ?? 0));
  });
  const indexes = { world: index(boundaries.world, false), brazil: index(boundaries.brazil, true) };
  const hits = (scope: 'world' | 'brazil') => [...totals.keys()].filter((n) => indexes[scope].has(normalizeName(n))).length;
  const scope = region === 'auto' ? (hits('brazil') > hits('world') ? 'brazil' : 'world') : region;
  const byArea = new Map<string, { value: number; label: string }>();
  const unmatched: string[] = [];
  totals.forEach((value, name) => {
    const ids = indexes[scope].get(normalizeName(name));
    if (!ids) {
      unmatched.push(name);
      return;
    }
    ids.forEach((id) => {
      const had = byArea.get(id);
      byArea.set(id, had ? { value: had.value + value, label: `${had.label}, ${name}` } : { value, label: name });
    });
  });
  const values = [...byArea.values()].map((v) => v.value);
  const min = values.length ? Math.min(...values) : 0;
  const max = values.length ? Math.max(...values) : 0;
  const type = measure ? look.type(measure) : undefined;
  return {
    scope,
    unmatched,
    features: {
      type: 'FeatureCollection',
      features: boundaries[scope].features.map((f) => {
        const hit = byArea.get(f.properties.id);
        return {
          ...f,
          properties: {
            ...f.properties,
            value: hit ? hit.value : null,
            label: hit ? hit.label : f.properties.name,
            fill: hit ? rampColor(hit.value, min, max, base) : empty,
            text: hit ? formatValue(hit.value, type) ?? String(hit.value) : '',
          },
        };
      }),
    },
  };
}

/** A bubble's radius (px) by area: from 4 to `maxRadius` as `value` goes to `max`; 6 without a size. */
export function bubbleRadius(value: number | null, max: number, maxRadius: number): number {
  if (value === null || !(max > 0)) return 6;
  return 4 + (maxRadius - 4) * Math.sqrt(Math.max(0, value) / max);
}

export type PopupField = { name: string; value: string };
export type PointProps = {
  label: string; group: string; color: string; radius: number; size: number | null; text: string;
  // Its place in the list (MapLibre hands properties back flattened: the popup reads the list).
  index: number;
  route: string; order: number | string; mark: string; fields: PopupField[];
};

/** The point map: a circle per row with a valid latitude and longitude, its legend's color and its
 * size's radius; the legend's groups in order. */
export function pointFeatures(
  rows: Row[], chart: ChartSpec, look: Lookup, palette: readonly string[], maxRadius: number,
): { features: FeatureCollection<Point, PointProps>; groups: { name: string; color: string }[] } {
  const key = (well: keyof ChartSpec['wells']) => {
    const f = chart.wells[well]?.[0];
    return f ? { field: f, key: rowKey(f, look.kind(f), chart) } : null;
  };
  const [lat, lng, size, legend, details] = [key('latitude'), key('longitude'), key('size'), key('legend'), key('details')];
  const [route, order, mark] = [key('route'), key('order'), key('mark')];
  const popup = (chart.wells.popup ?? []).map((f) => ({ field: f, key: rowKey(f, look.kind(f), chart) }));
  const text = (field: string, v: unknown) => (v === null || v === undefined || v === '' ? '' : formatValue(v, look.type(field)) ?? String(v));
  if (!lat || !lng) return { features: { type: 'FeatureCollection', features: [] }, groups: [] };
  const sizes = size ? rows.map((r) => num(r[size.key])).filter((v): v is number => v !== null) : [];
  const max = sizes.length ? Math.max(...sizes) : 0;
  const groups: { name: string; color: string }[] = [];
  const colorOf = (name: string) => {
    let g = groups.find((x) => x.name === name);
    if (!g) {
      g = { name, color: palette[groups.length % palette.length] };
      groups.push(g);
    }
    return g.color;
  };
  const features: Feature<Point, PointProps>[] = [];
  rows.forEach((r) => {
    const y = num(r[lat.key]);
    const x = num(r[lng.key]);
    if (y === null || x === null || Math.abs(y) > 90 || Math.abs(x) > 180) return;
    const group = legend ? formatValue(r[legend.key], look.type(legend.field)) ?? '(blank)' : '';
    const value = size ? num(r[size.key]) : null;
    const rawOrder = order ? r[order.key] : features.length;
    features.push({
      type: 'Feature',
      geometry: { type: 'Point', coordinates: [x, y] },
      properties: {
        label: details ? formatValue(r[details.key], look.type(details.field)) ?? '' : '',
        group,
        color: colorOf(group),
        radius: bubbleRadius(value, max, maxRadius),
        size: value,
        text: size && value !== null ? formatValue(value, look.type(size.field)) ?? String(value) : '',
        index: features.length,
        route: route ? String(r[route.key] ?? '') : '',
        order: num(rawOrder) ?? String(rawOrder ?? ''),
        mark: mark ? text(mark.field, r[mark.key]) : '',
        fields: popup.map((p) => ({ name: look.title(p.field), value: text(p.field, r[p.key]) })).filter((f) => f.value !== ''),
      },
    });
  });
  return { features: { type: 'FeatureCollection', features }, groups: legend ? groups : [] };
}

/** The box around the points ([[west, south], [east, north]]), or null without points. */
export function boundsOf(points: FeatureCollection<Point, any>): [[number, number], [number, number]] | null {
  if (!points.features.length) return null;
  const xs = points.features.map((f) => f.geometry.coordinates[0]);
  const ys = points.features.map((f) => f.geometry.coordinates[1]);
  return [[Math.min(...xs), Math.min(...ys)], [Math.max(...xs), Math.max(...ys)]];
}

export type RouteLine = { name: string; color: string; group: string; km: number; coordinates: [number, number][] };

/** Great-circle distance (km) between [lng, lat] points. */
function km([lng1, lat1]: [number, number], [lng2, lat2]: [number, number]): number {
  const rad = (d: number) => (d * Math.PI) / 180;
  const h = Math.sin(rad(lat2 - lat1) / 2) ** 2 + Math.cos(rad(lat1)) * Math.cos(rad(lat2)) * Math.sin(rad(lng2 - lng1) / 2) ** 2;
  return 6371 * 2 * Math.asin(Math.sqrt(h));
}

/** The routes: each route's points in order (numbers by value, else as text), colored by its first
 * point's legend; a route needs two points to draw. */
export function routeLines(points: FeatureCollection<Point, PointProps>): RouteLine[] {
  const by = new Map<string, Feature<Point, PointProps>[]>();
  points.features.forEach((f) => {
    if (!f.properties.route) return;
    by.set(f.properties.route, [...(by.get(f.properties.route) ?? []), f]);
  });
  const cmp = (a: number | string, b: number | string) => (typeof a === 'number' && typeof b === 'number'
    ? a - b
    : String(a).localeCompare(String(b), undefined, { numeric: true }));
  return [...by.entries()]
    .map(([name, list]) => {
      const sorted = [...list].sort((a, b) => cmp(a.properties.order, b.properties.order));
      const coordinates = sorted.map((f) => f.geometry.coordinates as [number, number]);
      return {
        name,
        color: sorted[0].properties.color,
        group: sorted[0].properties.group,
        km: coordinates.slice(1).reduce((sum, c, i) => sum + km(coordinates[i], c), 0),
        coordinates,
      };
    })
    .filter((l) => l.coordinates.length > 1);
}
