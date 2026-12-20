// A dashboard's sources: a table or a SQL statement of a database connection,
// read through the SQL runner with the viewer's RBAC. Each is shown to the
// dashboard as a virtual cube (`src_<id>`), so wells, visuals and filters work
// on its columns as on a cube's fields.

import type { CubeMeta, Member } from './meta';

export type ColumnKind = 'number' | 'time' | 'text';

export type SourceColumn = { name: string; kind: ColumnKind };

export type Source = {
  id: string;
  name: string;
  connection: string;
  // Exactly one of the two.
  table?: string;
  sql?: string;
  columns: SourceColumn[];
};

export const AGGS = ['sum', 'avg', 'min', 'max', 'count', 'count_distinct'] as const;
export type Agg = (typeof AGGS)[number];

export const SOURCE_PREFIX = 'src_';
export const COUNT_MEMBER = '__count';

export const sourceCubeName = (id: string) => `${SOURCE_PREFIX}${id}`;

export const isSourceMember = (member: string) => member.startsWith(SOURCE_PREFIX) && member.includes('.');

const AGG_TITLES: Record<Agg, string> = {
  sum: 'Sum of',
  avg: 'Average of',
  min: 'Min of',
  max: 'Max of',
  count: 'Count of',
  count_distinct: 'Distinct count of',
};

export const measureTitle = (column: string, agg: Agg) => `${AGG_TITLES[agg]} ${column}`;

export const measureName = (id: string, column: string, agg: Agg) => `${sourceCubeName(id)}.${column}__${agg}`;

/**
 * What a member of a source names: its source, its column (null for the row
 * count) and its aggregation (null for a field). A time field's granularity
 * suffix (`src_a.dt.month`, as `/load` rows key it) is dropped. Null for a
 * cube's member.
 */
export function parseMember(member: string): { sourceId: string; column: string | null; agg: Agg | null; count: boolean } | null {
  if (!isSourceMember(member)) return null;
  const dot = member.indexOf('.');
  const sourceId = member.slice(SOURCE_PREFIX.length, dot);
  let rest = member.slice(dot + 1);
  if (rest === COUNT_MEMBER) return { sourceId, column: null, agg: null, count: true };
  const sep = rest.lastIndexOf('__');
  if (sep > 0) {
    const agg = rest.slice(sep + 2) as Agg;
    if ((AGGS as readonly string[]).includes(agg)) return { sourceId, column: rest.slice(0, sep), agg, count: false };
  }
  const g = rest.lastIndexOf('.');
  if (g > 0) rest = rest.slice(0, g);
  return { sourceId, column: rest, agg: null, count: false };
}

/** The source as the dashboard's virtual cube. */
export function sourceCube(source: Source): CubeMeta {
  const cube = sourceCubeName(source.id);
  const field = (c: SourceColumn): Member => ({ name: `${cube}.${c.name}`, title: c.name, type: c.kind });
  return {
    name: cube,
    title: source.name,
    kind: 'source',
    measures: [
      { name: `${cube}.${COUNT_MEMBER}`, title: 'Count of rows', type: 'number' },
      // Every aggregation of every number column: a field dragged with any of
      // them is known by its name (the pane shows one row per column).
      ...source.columns.filter((c) => c.kind === 'number').flatMap((c) => AGGS.map((agg) => ({
        name: measureName(source.id, c.name, agg), title: measureTitle(c.name, agg), type: 'number',
      }))),
    ],
    dimensions: source.columns.filter((c) => c.kind !== 'time').map(field),
    timeDimensions: source.columns.filter((c) => c.kind === 'time').map(field),
  };
}

/**
 * The cube of the sources with every measure a chart of theirs uses: a
 * measure picked with another aggregation (`valor__avg`) is not among a
 * source's defaults, yet its title and kind must be known.
 */
export function sourceCubes(sources: Source[], used: string[] = []): CubeMeta[] {
  return sources.map((s) => {
    const cube = sourceCube(s);
    const have = new Set(cube.measures.map((m) => m.name));
    used.forEach((name) => {
      const m = parseMember(name);
      if (!m || m.sourceId !== s.id || !m.agg || !m.column || have.has(name)) return;
      if (!s.columns.some((c) => c.name === m.column)) return;
      have.add(name);
      cube.measures.push({ name, title: measureTitle(m.column, m.agg), type: 'number' });
    });
    return cube;
  });
}

const NUMBER = /^-?\d+(\.\d+)?([eE][-+]?\d+)?$/;
const TIME = /^\d{4}-\d{2}-\d{2}([ T]\d{2}:\d{2}(:\d{2}(\.\d+)?)?)?(Z|[+-]\d{2}:?\d{2})?$/;

/** Each column's kind from sample rows: numbers, ISO dates and times, else text. */
export function guessKinds(columns: string[], rows: unknown[][]): ColumnKind[] {
  return columns.map((_, i) => {
    const values = rows.map((r) => r[i]).filter((v) => v !== null && v !== undefined && v !== '');
    if (!values.length) return 'text';
    if (values.every((v) => (typeof v === 'number' && Number.isFinite(v)) || (typeof v === 'string' && NUMBER.test(v.trim())))) return 'number';
    if (values.every((v) => typeof v === 'string' && TIME.test(v.trim()))) return 'time';
    return 'text';
  });
}

let counter = 0;
export function newSourceId(existing: { id: string }[]): string {
  const taken = new Set(existing.map((s) => s.id));
  let id: string;
  do {
    counter += 1;
    id = `s${Date.now().toString(36)}${counter}`;
  } while (taken.has(id));
  return id;
}

const KINDS: ColumnKind[] = ['number', 'time', 'text'];
const isObject = (v: unknown): v is Record<string, any> => typeof v === 'object' && v !== null && !Array.isArray(v);

/** A stored source, or null when it cannot be read. */
export function parseSource(raw: unknown): Source | null {
  if (!isObject(raw)) return null;
  const { id, name, connection, table, sql, columns } = raw;
  if (typeof id !== 'string' || !/^[A-Za-z0-9]+$/.test(id)) return null;
  if (typeof connection !== 'string' || !connection) return null;
  const hasTable = typeof table === 'string' && table.trim() !== '';
  const hasSql = typeof sql === 'string' && sql.trim() !== '';
  if (hasTable === hasSql) return null;
  if (!Array.isArray(columns)) return null;
  const cols = columns
    .filter((c) => isObject(c) && typeof c.name === 'string' && c.name !== '')
    .map((c) => ({ name: String(c.name), kind: (KINDS.includes(c.kind) ? c.kind : 'text') as ColumnKind }));
  return {
    id,
    name: typeof name === 'string' && name.trim() ? name : (hasTable ? table : 'SQL'),
    connection,
    ...(hasTable ? { table } : { sql }),
    columns: cols,
  };
}

/**
 * The source measures the charts use, as one string: what decides the virtual
 * cubes' measures, so they are rebuilt only when it changes (not on every move,
 * resize or keystroke of a chart, which would reload every visual).
 */
export function sourceMeasureKey(charts: { wells: Record<string, string[] | undefined> }[]): string {
  const found = new Set<string>();
  charts.forEach((c) => Object.values(c.wells ?? {}).forEach((fields) => (fields ?? []).forEach((f) => {
    if (parseMember(f)?.agg) found.add(f);
  })));
  return [...found].sort().join(',');
}
