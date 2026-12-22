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
  // The asset icon (see ASSET_ICON_KINDS) and the kind as the data names it; the label under it;
  // the group it joins when zoomed out.
  icon: AssetIcon | ''; category: string; name: string; cluster: string;
};

export const ASSET_ICON_KINDS = ['fpso', 'fixed', 'semisub', 'onshore', 'well', 'pin'] as const;
export type AssetIcon = (typeof ASSET_ICON_KINDS)[number];

/** The icon of a kind of asset, read from its name (Portuguese or English). */
export function assetIconKind(kind: string): AssetIcon {
  const k = normalizeName(kind);
  if (!k) return 'pin';
  if (/\bfpso\b|\bfso\b|navio|ship/.test(k)) return 'fpso';
  if (/semi/.test(k)) return 'semisub';
  if (/\bfix|jaqueta|jacket|fixed/.test(k)) return 'fixed';
  if (/onshore|em terra|base|estacao|station|terminal/.test(k)) return 'onshore';
  if (/\bpoco|\bwell/.test(k)) return 'well';
  return 'pin';
}

/** The room the frame leaves around the points: what sits over the map (the legend and attribution
 * below, the zoom buttons right) and, with icons, the icon above each point and half its label to each side. */
export function framePadding(icons: boolean, coveredLeft = 0): { top: number; left: number; right: number; bottom: number } {
  const room = icons ? { top: 72, left: 96, right: 96, bottom: 72 } : { top: 24, left: 24, right: 56, bottom: 64 };
  // Visuals lying over the map's left side (format.mapInsetLeft): the points go right of them.
  return { ...room, left: room.left + coveredLeft };
}

export type MapMark = {
  key: string; longitude: number; latitude: number; title: string; count: number; icon: AssetIcon; indexes: number[];
};

/** The marks the icons draw: with `merge`, the points of one group are one mark at their centre
 * with their count and most common icon (a group of one stays the point itself); else a mark per point. */
export function mapMarks(points: FeatureCollection<Point, PointProps>, merge: boolean): MapMark[] {
  const single = (f: Feature<Point, PointProps>): MapMark => {
    const [longitude, latitude] = f.geometry.coordinates as [number, number];
    const p = f.properties;
    return {
      key: `p${p.index}`, longitude, latitude, title: p.name || p.label || p.category, count: 1, icon: p.icon || 'pin', indexes: [p.index],
    };
  };
  if (!merge) return points.features.map(single);
  const groups = new Map<string, Feature<Point, PointProps>[]>();
  const out: (MapMark | string)[] = [];
  points.features.forEach((f) => {
    const g = f.properties.cluster;
    if (!g) {
      out.push(single(f));
      return;
    }
    if (!groups.has(g)) {
      groups.set(g, []);
      out.push(g);
    }
    groups.get(g)!.push(f);
  });
  return out.map((m) => {
    if (typeof m !== 'string') return m;
    const list = groups.get(m)!;
    if (list.length === 1) return single(list[0]);
    const tally = new Map<AssetIcon, number>();
    list.forEach((f) => tally.set(f.properties.icon || 'pin', (tally.get(f.properties.icon || 'pin') ?? 0) + 1));
    const icon = [...tally.entries()].sort((a, b) => b[1] - a[1])[0][0];
    const mean = (i: 0 | 1) => list.reduce((a, f) => a + (f.geometry.coordinates[i] as number), 0) / list.length;
    return {
      key: `g${m}`, longitude: mean(0), latitude: mean(1), title: m, count: list.length, icon, indexes: list.map((f) => f.properties.index),
    };
  });
}

/** The kinds of asset on the map, once each, in order: the icon legend. */
export function iconLegend(points: FeatureCollection<Point, PointProps>): { icon: AssetIcon; name: string }[] {
  const seen = new Map<string, AssetIcon>();
  points.features.forEach((f) => {
    const p = f.properties;
    if (p.icon && p.category && !seen.has(p.category)) seen.set(p.category, p.icon);
  });
  return [...seen.entries()].map(([name, icon]) => ({ icon, name }));
}

/** A ring's coordinates ending where they start. */
export function closeRing(coords: [number, number][]): [number, number][] {
  if (coords.length < 2) return coords;
  const [a, b] = [coords[0], coords[coords.length - 1]];
  return a[0] === b[0] && a[1] === b[1] ? coords : [...coords, a];
}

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
  const [iconKey, labelKey, clusterKey] = [key('icon'), key('label'), key('cluster')];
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
        category: iconKey ? text(iconKey.field, r[iconKey.key]) : '',
        icon: iconKey ? assetIconKind(text(iconKey.field, r[iconKey.key])) : '',
        name: labelKey ? text(labelKey.field, r[labelKey.key]) : '',
        cluster: clusterKey ? text(clusterKey.field, r[clusterKey.key]) : '',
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

// ---- Secondary points (e.g. the wells of each unit) ----

export type SubPoint = { name: string; icon: AssetIcon; latitude: number; longitude: number; parent: string };

/** The secondary points of a point map, from their own query's rows. */
export function subPoints(rows: Row[], chart: ChartSpec, look: Lookup): SubPoint[] {
  const key = (well: keyof ChartSpec['wells']) => {
    const f = chart.wells[well]?.[0];
    return f ? { field: f, key: rowKey(f, look.kind(f), chart) } : null;
  };
  const [lat, lng, label, icon, parent] = [key('subLatitude'), key('subLongitude'), key('subLabel'), key('subIcon'), key('subParent')];
  if (!lat || !lng) return [];
  const text = (k: { field: string; key: string } | null, r: Row) => {
    const v = k ? r[k.key] : null;
    return v === null || v === undefined || v === '' ? '' : formatValue(v, look.type(k!.field)) ?? String(v);
  };
  return rows.flatMap((r) => {
    const latitude = num(r[lat.key]);
    const longitude = num(r[lng.key]);
    if (latitude === null || longitude === null || Math.abs(latitude) > 90 || Math.abs(longitude) > 180) return [];
    return [{ name: text(label, r), icon: icon ? assetIconKind(text(icon, r)) : 'pin', latitude, longitude, parent: text(parent, r) }];
  });
}

/** A line from each secondary point's main point (matched by its label) to it. */
export function subLinks(
  subs: SubPoint[], mains: { name: string; longitude: number; latitude: number }[],
): { name: string; coordinates: [number, number][] }[] {
  const at = new Map(mains.filter((m) => m.name).map((m) => [m.name, [m.longitude, m.latitude] as [number, number]]));
  return subs.flatMap((s) => {
    const from = at.get(s.parent);
    return from ? [{ name: s.name, coordinates: [from, [s.longitude, s.latitude] as [number, number]] }] : [];
  });
}

/** Secondary points show from `minZoom` on, or always when the map holds a few main points. */
export function showSubPoints(zoom: number, minZoom: number, mains: number): boolean {
  return zoom >= minZoom || (mains > 0 && mains <= 3);
}

type Bounds = [[number, number], [number, number]];
/** The frame of the main points, widened to their secondary points on a selection (a few main points). */
export function frameWithSubs(bounds: Bounds | null, subs: SubPoint[], mains: number): Bounds | null {
  if (!bounds || !subs.length || !showSubPoints(0, Infinity, mains)) return bounds;
  const xs = [bounds[0][0], bounds[1][0], ...subs.map((s) => s.longitude)];
  const ys = [bounds[0][1], bounds[1][1], ...subs.map((s) => s.latitude)];
  return [[Math.min(...xs), Math.min(...ys)], [Math.max(...xs), Math.max(...ys)]];
}
