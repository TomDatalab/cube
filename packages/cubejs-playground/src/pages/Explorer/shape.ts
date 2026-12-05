// Rows of `/load` shaped for each visual.

import { shade } from '../../QueryBuilderV2/utils/chart-colors';
import { formatValue, Row } from '../Schema/preview';
import { ChartSpec, MemberKind, rowKey, TOP_SLICES } from './dashboards';

export type Lookup = {
  kind: (field: string) => MemberKind | undefined;
  title: (field: string) => string;
  type: (field: string) => string | undefined;
};

export const num = (v: unknown): number | null => {
  if (v === null || v === undefined || v === '') return null;
  const n = typeof v === 'number' ? v : Number(v);
  return Number.isFinite(n) ? n : null;
};

const first = (chart: ChartSpec, well: keyof ChartSpec['wells']) => chart.wells[well]?.[0];

/** A field's value as text for an axis, a slice or a cell. */
export function label(value: unknown, field: string | undefined, look: Lookup): string {
  if (!field) return '';
  const kind = look.kind(field);
  return formatValue(value, kind === 'time' ? 'time' : look.type(field)) ?? '(blank)';
}

export type Series = { key: string; name: string; measure: string };

/**
 * Category × series points: one point per X-axis value, one series per
 * measure, or per Legend value (× measure) when the Legend well is used.
 */
export function cartesian(rows: Row[], chart: ChartSpec, look: Lookup, measureWell: 'values' | 'values2' = 'values') {
  const [axis, axis2] = chart.wells.axis ?? [];
  const legend = first(chart, 'legend');
  const measures = chart.wells[measureWell] ?? [];
  const axisKey = axis ? rowKey(axis, look.kind(axis), chart) : null;
  const axis2Key = axis2 ? rowKey(axis2, look.kind(axis2), chart) : null;
  const legendKey = legend ? rowKey(legend, look.kind(legend), chart) : null;
  const series = new Map<string, Series>();
  const points = new Map<string, Record<string, any>>();

  rows.forEach((r) => {
    const x = axisKey ? label(r[axisKey], axis, look) : 'Total';
    const x2 = axis2Key ? label(r[axis2Key], axis2, look) : null;
    const id = x2 == null ? x : `${x}\u0000${x2}`;
    const point = points.get(id) ?? (x2 == null ? { __x: x } : { __x: x, __x2: x2 });
    points.set(id, point);
    const lv = legendKey ? label(r[legendKey], legend, look) : null;
    measures.forEach((m) => {
      let name = look.title(m);
      if (lv != null) name = measures.length > 1 ? `${lv} · ${look.title(m)}` : lv;
      const sid = lv == null ? m : `${lv}\u0000${m}`;
      let s = series.get(sid);
      if (!s) {
        s = { key: `s${series.size}`, name, measure: m };
        series.set(sid, s);
      }
      point[s.key] = (point[s.key] ?? 0) + (num(r[m]) ?? 0);
    });
  });
  return { data: [...points.values()], series: [...series.values()] };
}

/** Name/value pairs, largest first; past TOP_SLICES the rest is "Other". */
export function slices(rows: Row[], chart: ChartSpec, look: Lookup, limit = TOP_SLICES) {
  const cat = first(chart, 'axis');
  const m = first(chart, 'values');
  if (!m) return [];
  const key = cat ? rowKey(cat, look.kind(cat), chart) : null;
  const sums = new Map<string, number>();
  rows.forEach((r) => {
    const name = key ? label(r[key], cat, look) : look.title(m);
    sums.set(name, (sums.get(name) ?? 0) + (num(r[m]) ?? 0));
  });
  const all = [...sums.entries()].map(([name, value]) => ({ name, value })).sort((a, b) => b.value - a.value);
  if (all.length <= limit) return all;
  const rest = all.slice(limit - 1).reduce((s, x) => s + x.value, 0);
  return [...all.slice(0, limit - 1), { name: 'Other', value: rest }];
}

type Ring = { name: string; value: number; children?: Ring[] };

/** Category > detail nesting for the treemap and the sunburst: a level per field, the category
 * first and then each detail in order (the treemap takes one, the sunburst any number), each
 * level's items largest first. Without a category, one group named after the measure. */
export function hierarchy(rows: Row[], chart: ChartSpec, look: Lookup): Ring[] {
  const m = first(chart, 'values');
  if (!m) return [];
  const category = first(chart, 'axis');
  const levels = [category, ...(chart.wells.details ?? [])].filter((f): f is string => Boolean(f));
  const keys = levels.map((f) => rowKey(f, look.kind(f), chart));
  type Node = { value: number; children: Map<string, Node> };
  const root: Node = { value: 0, children: new Map() };
  rows.forEach((r) => {
    const v = Math.max(0, num(r[m]) ?? 0);
    const path = category ? levels.map((f, i) => label(r[keys[i]], f, look)) : [look.title(m)];
    let at = root;
    at.value += v;
    path.forEach((name) => {
      const next = at.children.get(name) ?? { value: 0, children: new Map() };
      at.children.set(name, next);
      next.value += v;
      at = next;
    });
  });
  const out = (node: Node): Ring[] => [...node.children.entries()]
    .map(([name, child]) => (child.children.size ? { name, value: child.value, children: out(child) } : { name, value: child.value }))
    .sort((a, b) => b.value - a.value);
  return out(root);
}

export type SunburstNode = { name: string; value: number; fill: string; children?: SunburstNode[] };

/** The sunburst's data as the Bundle Size Sunburst example colors it: each inner arc its
 * palette color, the arcs around it the same hue, lighter a ring out and apart from their
 * siblings. The root carries the total, which recharts scales the angles by (1 when all are
 * zero, so nothing is NaN). */
export function sunburstRings(groups: Ring[], palette: readonly string[]): { name: string; value: number; children: SunburstNode[] } {
  const paint = (node: Ring, base: string, depth: number, i: number, n: number): SunburstNode => {
    const spread = n > 1 ? i / (n - 1) - 0.5 : 0;
    const fill = depth === 0 ? base : shade(base, depth * 0.06 + spread * 0.16, -depth * 0.04);
    const kids = node.children ?? [];
    return {
      name: node.name,
      value: node.value,
      fill,
      ...(kids.length ? { children: kids.map((k, j) => paint(k, base, depth + 1, j, kids.length)) } : {}),
    };
  };
  const children = groups.map((g, i) => paint(g, palette[i % palette.length], 0, 0, 1));
  const total = children.reduce((sum, g) => sum + g.value, 0) || 1;
  return { name: 'Total', value: total, children };
}

/** Floating bars from the running total, then the total itself. */
export function waterfall(rows: Row[], chart: ChartSpec, look: Lookup) {
  const cat = first(chart, 'axis');
  const m = first(chart, 'values');
  if (!m) return [];
  const key = cat ? rowKey(cat, look.kind(cat), chart) : null;
  let total = 0;
  const out = rows.map((r) => {
    const v = num(r[m]) ?? 0;
    const start = total;
    total += v;
    return { __x: key ? label(r[key], cat, look) : look.title(m), range: [start, total] as [number, number], value: v, up: v >= 0 };
  });
  return [...out, { __x: 'Total', range: [0, total] as [number, number], value: total, up: true, total: true }];
}

/** Two measures per category: low/high (range area) or left/right (pyramid). */
export function pairs(rows: Row[], chart: ChartSpec, look: Lookup) {
  const cat = first(chart, 'axis');
  const a = first(chart, 'values');
  const b = first(chart, 'values2');
  if (!a || !b) return [];
  const key = cat ? rowKey(cat, look.kind(cat), chart) : null;
  return rows.map((r) => ({ __x: key ? label(r[key], cat, look) : '', a: num(r[a]) ?? 0, b: num(r[b]) ?? 0 }));
}

/** Points of a scatter (or bubble): x, y, size, the point's name, its group. */
export function points(rows: Row[], chart: ChartSpec, look: Lookup) {
  const x = first(chart, 'values');
  const y = first(chart, 'values2');
  const z = first(chart, 'size');
  const detail = first(chart, 'details');
  const legend = first(chart, 'legend');
  if (!x || !y) return [];
  const dk = detail ? rowKey(detail, look.kind(detail), chart) : null;
  const lk = legend ? rowKey(legend, look.kind(legend), chart) : null;
  const groups = new Map<string, any[]>();
  rows.forEach((r) => {
    const g = lk ? label(r[lk], legend, look) : look.title(y);
    const list = groups.get(g) ?? [];
    groups.set(g, list);
    list.push({ x: num(r[x]), y: num(r[y]), z: z ? num(r[z]) : 1, name: dk ? label(r[dk], detail, look) : '' });
  });
  return [...groups.entries()].map(([name, data]) => ({ name, data }));
}

/** A card's number: the sum of its measure over the rows. */
export function total(rows: Row[], field: string | undefined): number | null {
  if (!field) return null;
  let any = false;
  const sum = rows.reduce((s, r) => {
    const v = num(r[field]);
    if (v != null) any = true;
    return s + (v ?? 0);
  }, 0);
  return any ? sum : null;
}

/** Compact numbers for axes and cards: 1.2K, 3.4M. */
export function compact(v: unknown): string {
  const n = num(v);
  if (n == null) return '';
  return new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 }).format(n);
}

const value = (r: Row, chart: ChartSpec, well: keyof ChartSpec['wells']) => {
  const f = first(chart, well);
  return f ? num(r[f]) : null;
};

const axisLabel = (r: Row, chart: ChartSpec, look: Lookup) => {
  const axis = first(chart, 'axis');
  return axis ? label(r[rowKey(axis, look.kind(axis), chart)], axis, look) : '';
};

/** Floating bars between Low and High (ranged columns, timeline). */
export function ranges(rows: Row[], chart: ChartSpec, look: Lookup) {
  return rows.map((r) => {
    const lo = value(r, chart, 'low') ?? 0;
    const hi = value(r, chart, 'high') ?? 0;
    return { __x: axisLabel(r, chart, look), range: [Math.min(lo, hi), Math.max(lo, hi)] as [number, number], low: lo, high: hi };
  });
}

/** Candles: the low-high wick as the bar's range, open and close inside it. */
export function candles(rows: Row[], chart: ChartSpec, look: Lookup) {
  return rows.map((r) => {
    const open = value(r, chart, 'open') ?? 0;
    const close = value(r, chart, 'close') ?? 0;
    const lo = Math.min(value(r, chart, 'low') ?? Math.min(open, close), open, close);
    const hi = Math.max(value(r, chart, 'high') ?? Math.max(open, close), open, close);
    return { __x: axisLabel(r, chart, look), range: [lo, hi] as [number, number], open, close, low: lo, high: hi, up: close >= open };
  });
}

/** Boxes: minimum to maximum as the bar's range, the quartiles and median inside. */
export function boxes(rows: Row[], chart: ChartSpec, look: Lookup) {
  return rows.map((r) => {
    const vals = (['qmin', 'q1', 'median', 'q3', 'qmax'] as const).map((w) => value(r, chart, w) ?? 0);
    const [qmin, q1, median, q3, qmax] = [...vals].sort((a, b) => a - b);
    return { __x: axisLabel(r, chart, look), range: [qmin, qmax] as [number, number], qmin, q1, median, q3, qmax };
  });
}

/** The least-squares line through (i, y): its value at each i. */
export function bestFit(ys: (number | null)[]): (number | null)[] {
  const pts = ys.map((y, i) => [i, y] as const).filter((p): p is readonly [number, number] => p[1] != null);
  if (pts.length < 2) return ys.map(() => null);
  const n = pts.length;
  const sx = pts.reduce((s, p) => s + p[0], 0);
  const sy = pts.reduce((s, p) => s + p[1], 0);
  const sxx = pts.reduce((s, p) => s + p[0] * p[0], 0);
  const sxy = pts.reduce((s, p) => s + p[0] * p[1], 0);
  const d = n * sxx - sx * sx;
  const slope = d === 0 ? 0 : (n * sxy - sx * sy) / d;
  const icpt = (sy - slope * sx) / n;
  return ys.map((_y, i) => Math.round((icpt + slope * i) * 1000) / 1000);
}

/** The least-squares line through scattered points, as its two ends. */
export function fitLine(pts: { x: number | null; y: number | null }[]) {
  const ok = pts.filter((p): p is { x: number; y: number } => p.x != null && p.y != null);
  if (ok.length < 2) return [];
  const n = ok.length;
  const sx = ok.reduce((s, p) => s + p.x, 0);
  const sy = ok.reduce((s, p) => s + p.y, 0);
  const sxx = ok.reduce((s, p) => s + p.x * p.x, 0);
  const sxy = ok.reduce((s, p) => s + p.x * p.y, 0);
  const d = n * sxx - sx * sx;
  const slope = d === 0 ? 0 : (n * sxy - sx * sy) / d;
  const icpt = (sy - slope * sx) / n;
  const xs = ok.map((p) => p.x);
  const [lo, hi] = [Math.min(...xs), Math.max(...xs)];
  return [{ x: lo, y: icpt + slope * lo }, { x: hi, y: icpt + slope * hi }];
}

/** Where the reference line goes over the series' values, or null. */
export function referenceAt(kind: string, values: (number | null | undefined)[], fixed: number | null): number | null {
  const v = values.filter((x): x is number => typeof x === 'number' && Number.isFinite(x));
  if (kind === 'value') return fixed;
  if (kind === 'zero') return 0;
  if (!v.length) return null;
  if (kind === 'average') return v.reduce((s, x) => s + x, 0) / v.length;
  if (kind === 'max') return Math.max(...v);
  if (kind === 'min') return Math.min(...v);
  return null;
}
