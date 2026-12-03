// Rows of `/load` shaped for each visual.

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
  const axis = first(chart, 'axis');
  const legend = first(chart, 'legend');
  const measures = chart.wells[measureWell] ?? [];
  const axisKey = axis ? rowKey(axis, look.kind(axis), chart) : null;
  const legendKey = legend ? rowKey(legend, look.kind(legend), chart) : null;
  const series = new Map<string, Series>();
  const points = new Map<string, Record<string, any>>();

  rows.forEach((r) => {
    const x = axisKey ? label(r[axisKey], axis, look) : 'Total';
    const point = points.get(x) ?? { __x: x };
    points.set(x, point);
    const lv = legendKey ? label(r[legendKey], legend, look) : null;
    measures.forEach((m) => {
      const name = lv == null ? look.title(m) : (measures.length > 1 ? `${lv} · ${look.title(m)}` : lv);
      const id = lv == null ? m : `${lv}\u0000${m}`;
      let s = series.get(id);
      if (!s) {
        s = { key: `s${series.size}`, name, measure: m };
        series.set(id, s);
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

/** Category > detail nesting for the treemap and the sunburst. */
export function hierarchy(rows: Row[], chart: ChartSpec, look: Lookup) {
  const outer = first(chart, 'axis');
  const inner = first(chart, 'details');
  const m = first(chart, 'values');
  if (!m) return [];
  const ok = outer ? rowKey(outer, look.kind(outer), chart) : null;
  const ik = inner ? rowKey(inner, look.kind(inner), chart) : null;
  const groups = new Map<string, Map<string, number>>();
  rows.forEach((r) => {
    const g = ok ? label(r[ok], outer, look) : look.title(m);
    const d = ik ? label(r[ik], inner, look) : null;
    const map = groups.get(g) ?? new Map<string, number>();
    groups.set(g, map);
    const k = d ?? '';
    map.set(k, (map.get(k) ?? 0) + Math.max(0, num(r[m]) ?? 0));
  });
  return [...groups.entries()].map(([name, children]) => {
    const kids = [...children.entries()].filter(([k]) => k !== '').map(([n, value]) => ({ name: n, value }));
    const value = [...children.values()].reduce((s, v) => s + v, 0);
    return kids.length ? { name, value, children: kids.sort((a, b) => b.value - a.value) } : { name, value };
  }).sort((a, b) => b.value - a.value);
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
