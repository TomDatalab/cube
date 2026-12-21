// Rows of `/load` as the columns uPlot draws: one array of X values, one per Y field.

import { Row } from '../Schema/preview';
import { ChartSpec, rowKey } from './dashboards';
import { Lookup, num } from './shape';
import { VISUAL_BY_ID, WellId } from './visuals';

export type XKind = 'time' | 'number' | 'category';

export type BigColumns = {
  // How X reads: times (seconds, UTC), numbers, or text placed one after another.
  x: XKind;
  data: [number[], ...(number | null)[][]];
  xLabel: string;
  // A series per field of the chart's wells after X, in the order the visual lists them.
  series: { field: string; label: string; well: WellId }[];
  // The X-axis text of each position, for categories.
  categories: string[];
  rows: number;
  // Rows left out: no X value.
  skipped: number;
};

// Times from `/load` carry no zone: they are read, and shown, as UTC.
const seconds = (v: unknown): number | null => {
  if (v === null || v === undefined || v === '') return null;
  if (typeof v === 'number') return v / 1000;
  const text = String(v);
  const ms = Date.parse(/[zZ]|[+-]\d\d:?\d\d$/.test(text) || !text.includes('T') ? text : `${text}Z`);
  return Number.isFinite(ms) ? ms / 1000 : null;
};

/** How the chart's X field reads, and a reader of its values. */
function xReader(rows: Row[], chart: ChartSpec, look: Lookup) {
  const field = chart.wells.axis?.[0] ?? '';
  const key = rowKey(field, look.kind(field), chart);
  const firstX = rows.find((r) => r[key] !== null && r[key] !== undefined && r[key] !== '')?.[key];
  const kind: XKind = look.kind(field) === 'time' || look.type(field) === 'time'
    ? 'time'
    : num(firstX) !== null ? 'number' : 'category';
  // Text in the order it first comes, the same text at the same place.
  const categories: string[] = [];
  const at = new Map<string, number>();
  const read = (row: Row): number | null => {
    const raw = row[key];
    if (kind === 'time') return seconds(raw);
    if (kind === 'number') return num(raw);
    if (raw === null || raw === undefined) return null;
    const text = String(raw);
    let i = at.get(text);
    if (i === undefined) {
      i = categories.length;
      categories.push(text);
      at.set(text, i);
    }
    return i;
  };
  return {
    field, kind, categories, read,
  };
}

/** The fields of the chart's wells after X, in the visual's order. */
function yFields(chart: ChartSpec): { field: string; well: WellId }[] {
  return VISUAL_BY_ID[chart.visual].wells
    .filter((w) => w.id !== 'axis')
    .flatMap((w) => (chart.wells[w.id] ?? []).map((field) => ({ field, well: w.id })));
}

export function bigColumns(rows: Row[], chart: ChartSpec, look: Lookup): BigColumns {
  const x = xReader(rows, chart, look);
  const fields = yFields(chart);
  const yKeys = fields.map(({ field }) => rowKey(field, look.kind(field), chart));

  const xs: number[] = [];
  const ys: (number | null)[][] = yKeys.map(() => []);
  let skipped = 0;
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    const value = x.read(row);
    if (value === null) {
      skipped += 1;
      continue;
    }
    xs.push(value);
    for (let s = 0; s < yKeys.length; s += 1) ys[s].push(num(row[yKeys[s]]));
  }

  const out = {
    x: x.kind,
    xLabel: look.title(x.field),
    series: fields.map(({ field, well }) => ({ field, well, label: look.title(field) })),
    categories: x.categories,
    rows: rows.length,
    skipped,
  };
  // uPlot wants X ascending; the query asks for it, a sort covers what came otherwise.
  const order = ascending(xs);
  if (order && x.kind !== 'category') {
    const pick = <T>(col: T[]) => order.map((i) => col[i]);
    return { ...out, data: [pick(xs), ...ys.map(pick)] };
  }
  return { ...out, data: [xs, ...ys] };
}

/** The positions that put `xs` in order, or null when it already is. */
function ascending(xs: number[]): number[] | null {
  for (let i = 1; i < xs.length; i += 1) {
    if (xs[i - 1] > xs[i]) return xs.map((_, j) => j).sort((a, b) => xs[a] - xs[b]);
  }
  return null;
}

/** Each series on top of the ones before it; a gap counts as nothing. */
export function stack(series: (number | null)[][]): number[][] {
  const out: number[][] = [];
  series.forEach((ys, s) => {
    out.push(ys.map((v, i) => (s ? out[s - 1][i] : 0) + (v ?? 0)));
  });
  return out;
}

export type HeatCells = {
  x: XKind;
  // Per cell: X, and the position of its Y category.
  data: [number[], number[]];
  values: (number | null)[];
  // The lowest and highest value, for the color scale.
  range: [number, number];
  xLabel: string;
  yLabel: string;
  valueLabel: string;
  categories: string[];
  yCategories: string[];
  rows: number;
  skipped: number;
};

/** A heat map's cells: X, the Y category (in alphabetical order) and the value that colors it. */
export function heatCells(rows: Row[], chart: ChartSpec, look: Lookup): HeatCells {
  const x = xReader(rows, chart, look);
  const yField = chart.wells.details?.[0] ?? '';
  const vField = chart.wells.values?.[0] ?? '';
  const yKey = rowKey(yField, look.kind(yField), chart);
  const vKey = rowKey(vField, look.kind(vField), chart);
  const yCategories = [...new Set(rows.map((r) => r[yKey]).filter((v) => v !== null && v !== undefined).map(String))]
    .sort((a, b) => a.localeCompare(b));
  const yAt = new Map(yCategories.map((c, i) => [c, i]));

  const xs: number[] = [];
  const ys: number[] = [];
  const values: (number | null)[] = [];
  let skipped = 0;
  let lo = Infinity;
  let hi = -Infinity;
  for (const row of rows) {
    const raw = row[yKey];
    const y = raw === null || raw === undefined ? undefined : yAt.get(String(raw));
    const value = y === undefined ? null : x.read(row);
    if (value === null || y === undefined) {
      skipped += 1;
      continue;
    }
    const v = num(row[vKey]);
    xs.push(value);
    ys.push(y);
    values.push(v);
    if (v !== null) {
      lo = Math.min(lo, v);
      hi = Math.max(hi, v);
    }
  }
  return {
    x: x.kind,
    data: [xs, ys],
    values,
    range: Number.isFinite(lo) ? [lo, hi] : [0, 0],
    xLabel: look.title(x.field),
    yLabel: look.title(yField),
    valueLabel: look.title(vField),
    categories: x.categories,
    yCategories,
    rows: rows.length,
    skipped,
  };
}
