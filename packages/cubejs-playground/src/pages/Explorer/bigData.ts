// Rows of `/load` as the columns uPlot draws: one array of X values, one per Y-axis field.

import { Row } from '../Schema/preview';
import { ChartSpec, rowKey } from './dashboards';
import { Lookup, num } from './shape';

export type BigColumns = {
  // How X reads: times (seconds, UTC), numbers, or text placed one after another.
  x: 'time' | 'number' | 'category';
  data: [number[], ...(number | null)[][]];
  xLabel: string;
  series: { field: string; label: string }[];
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

export function bigColumns(rows: Row[], chart: ChartSpec, look: Lookup): BigColumns {
  const xField = chart.wells.axis?.[0] ?? '';
  const yFields = chart.wells.values ?? [];
  const xKey = rowKey(xField, look.kind(xField), chart);
  const yKeys = yFields.map((f) => rowKey(f, look.kind(f), chart));
  const firstX = rows.find((r) => r[xKey] !== null && r[xKey] !== undefined && r[xKey] !== '')?.[xKey];
  const x: BigColumns['x'] = look.kind(xField) === 'time' || look.type(xField) === 'time'
    ? 'time'
    : num(firstX) !== null ? 'number' : 'category';

  const xs: number[] = [];
  const ys: (number | null)[][] = yKeys.map(() => []);
  const categories: string[] = [];
  let skipped = 0;
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    const raw = row[xKey];
    let value: number | null;
    if (x === 'time') value = seconds(raw);
    else if (x === 'number') value = num(raw);
    else if (raw === null || raw === undefined) value = null;
    else {
      value = categories.length;
      categories.push(String(raw));
    }
    if (value === null) {
      skipped += 1;
      continue;
    }
    xs.push(value);
    for (let s = 0; s < yKeys.length; s += 1) ys[s].push(num(row[yKeys[s]]));
  }

  // uPlot wants X ascending; the query asks for it, a sort covers what came otherwise.
  let sorted = true;
  for (let i = 1; i < xs.length && sorted; i += 1) sorted = xs[i - 1] <= xs[i];
  if (!sorted && x !== 'category') {
    const order = xs.map((_, i) => i).sort((a, b) => xs[a] - xs[b]);
    const pick = <T>(col: T[]) => order.map((i) => col[i]);
    return {
      x, data: [pick(xs), ...ys.map(pick)], xLabel: look.title(xField), series: series(yFields, look), categories, rows: rows.length, skipped,
    };
  }
  return {
    x, data: [xs, ...ys], xLabel: look.title(xField), series: series(yFields, look), categories, rows: rows.length, skipped,
  };
}

const series = (fields: string[], look: Lookup) => fields.map((field) => ({ field, label: look.title(field) }));
