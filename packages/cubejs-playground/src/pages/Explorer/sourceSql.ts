// A visual's `/load`-shaped query on a source (a table or statement of a
// connection), compiled to one SELECT in the connection's dialect. The SQL
// runner then applies the viewer's RBAC to it, and checks it as it checks a
// statement typed in the runner: so the compiler uses only the functions the
// runner allows a restricted user (`date_trunc`, `toStartOf*`, `concat`, …).

import { DateRange } from './dashboards';
import { periodRange } from './filters';
import { Agg, Source, parseMember } from './sources';

/** The rows a statement may ask for, as the runner's MAX_LIMIT. */
export const MAX_SOURCE_ROWS = 10000;

type Family = 'postgres' | 'mysql' | 'clickhouse' | 'bigquery' | 'hive' | 'sqlite';

// The dialects the runner parses (`Dialect::as_str` of the server's planner).
const FAMILIES: Record<string, Family> = {
  postgres: 'postgres',
  redshift: 'postgres',
  crate: 'postgres',
  vertica: 'postgres',
  quest_db: 'postgres',
  snowflake: 'postgres',
  databricks: 'postgres',
  duck_db: 'postgres',
  presto: 'postgres',
  trino: 'postgres',
  my_sql: 'mysql',
  cube_store: 'mysql',
  mongo_bi: 'mysql',
  click_house: 'clickhouse',
  big_query: 'bigquery',
  hive: 'hive',
  sqlite: 'sqlite',
};

// Where a backslash escapes in a string literal, the runner refuses it.
const BACKSLASH_REFUSED = new Set(['redshift', 'my_sql', 'cube_store', 'mongo_bi', 'click_house', 'big_query', 'snowflake', 'databricks', 'hive']);
// Identifiers quoted with backticks.
const BACKTICKS = new Set(['my_sql', 'cube_store', 'mongo_bi', 'big_query', 'databricks', 'hive']);

const familyOf = (dialect: string): Family => {
  const f = FAMILIES[dialect];
  if (!f) throw new Error(`Dashboards cannot read ${dialect} connections yet`);
  return f;
};

// A name quoted as a model writes it: "x", `x` or [x].
const QUOTED = /^(?:"(?:[^"]|"")*"|`(?:[^`]|``)*`|\[[^\]]*\])$/;

/** A name without the quotes a model may write it in (`event_id` → event_id). */
export function unquote(name: string): string {
  if (!QUOTED.test(name)) return name;
  const q = name[0];
  const inner = name.slice(1, -1);
  return q === '[' ? inner : inner.split(q + q).join(q);
}

// Words that cannot stand bare as a column name in one dialect or another.
const RESERVED = new Set(`all and any array as asc between both by case cast check collate column constraint create cross
current current_date current_time current_timestamp current_user default desc distinct do else end except false fetch for
foreign from full grant group having in inner intersect interval into is join key lateral leading left like limit natural not
null offset on only or order outer over partition primary references right rows select session_user some table then to
trailing true union unique user using values when where window with`.split(/\s+/));

/** A column name as the dialect reads it: bare when plain lower case, as written when quoted. */
export function quoteIdent(name: string, dialect: string): string {
  if (/^[a-z_][a-z0-9_]*$/.test(name) && !RESERVED.has(name)) return name;
  if (QUOTED.test(name)) return name;
  const q = BACKTICKS.has(dialect) ? '`' : '"';
  return `${q}${name.split(q).join(q + q)}${q}`;
}

/** A value as a literal of the dialect; numbers bare (`asNumber`) when they read as one. */
export function literal(value: unknown, dialect: string, asNumber = false): string {
  const text = String(value ?? '');
  if (asNumber && /^-?\d+(\.\d+)?([eE][-+]?\d+)?$/.test(text.trim())) return text.trim();
  if (text.includes('\\') && BACKSLASH_REFUSED.has(dialect)) {
    throw new Error('This connection does not accept backslashes in values');
  }
  return `'${text.split("'").join("''")}'`;
}

const GROUPINGS = new Set(['day', 'week', 'month', 'quarter', 'year']);

function bucket(expr: string, granularity: string, dialect: string): string {
  const g = String(granularity).toLowerCase();
  // Only a known grouping reaches the SQL (a dashboard's JSON can be edited).
  if (!GROUPINGS.has(g)) unknown(granularity);
  switch (familyOf(dialect)) {
    case 'postgres':
      return `date_trunc('${g}', ${expr})`;
    case 'clickhouse':
      return {
        day: `toStartOfDay(${expr})`,
        week: `toStartOfWeek(${expr}, 1)`,
        month: `toStartOfMonth(${expr})`,
        quarter: `toStartOfQuarter(${expr})`,
        year: `toStartOfYear(${expr})`,
      }[g] ?? unknown(g);
    case 'bigquery':
      return `date_trunc(${expr}, ${g === 'week' ? 'WEEK(MONDAY)' : g.toUpperCase()})`;
    case 'mysql':
      return {
        day: `date(${expr})`,
        week: `date_sub(date(${expr}), INTERVAL (dayofweek(${expr}) + 5) % 7 DAY)`,
        month: `concat(year(${expr}), '-', lpad(month(${expr}), 2, '0'), '-01')`,
        quarter: `concat(year(${expr}), '-', lpad((quarter(${expr}) - 1) * 3 + 1, 2, '0'), '-01')`,
        year: `concat(year(${expr}), '-01-01')`,
      }[g] ?? unknown(g);
    case 'hive':
      return {
        day: `to_date(${expr})`,
        week: `date_sub(to_date(${expr}), (dayofweek(${expr}) + 5) % 7)`,
        month: `trunc(${expr}, 'MM')`,
        quarter: `trunc(${expr}, 'Q')`,
        year: `trunc(${expr}, 'YY')`,
      }[g] ?? unknown(g);
    case 'sqlite':
      if (g === 'quarter') throw new Error('Quarters are not available on SQLite');
      return {
        day: `date(${expr})`,
        week: `date(${expr}, 'weekday 0', '-6 days')`,
        month: `date(${expr}, 'start of month')`,
        year: `date(${expr}, 'start of year')`,
      }[g] ?? unknown(g);
    default:
      return unknown(g);
  }
}

function unknown(granularity: string): never {
  throw new Error(`Unknown time grouping ${granularity}`);
}

const AGG_SQL: Record<Agg, (x: string) => string> = {
  sum: (x) => `sum(${x})`,
  avg: (x) => `avg(${x})`,
  min: (x) => `min(${x})`,
  max: (x) => `max(${x})`,
  count: (x) => `count(${x})`,
  count_distinct: (x) => `count(DISTINCT ${x})`,
};

/** The day after `YYYY-MM-DD` (the end of a range of whole days is included). */
function nextDay(text: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text.trim());
  if (!m) return text;
  const d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3] + 1));
  return d.toISOString().slice(0, 10);
}

const isDay = (text: string) => /^\d{4}-\d{2}-\d{2}$/.test(text.trim());

type Compiled = {
  sql: string;
  // Each selected expression's alias and the `/load` row keys it answers.
  columns: { alias: string; keys: string[] }[];
};

/**
 * The SELECT of `query` (measures, dimensions, timeDimensions, filters,
 * order, limit) on `source`. Throws an Error with the message a visual shows.
 */
export function compileSourceQuery(source: Source, dialect: string, query: Record<string, any>, today: Date = new Date()): Compiled {
  familyOf(dialect);
  const columnOf = (member: string) => {
    const m = parseMember(member);
    if (!m || m.sourceId !== source.id) throw new Error(`A visual reads one source: ${member} is not a field of ${source.name}`);
    if (m.column !== null && !source.columns.some((c) => c.name === m.column)) {
      throw new Error(`${source.name} has no column ${m.column}`);
    }
    return m;
  };
  const kindOf = (column: string) => source.columns.find((c) => c.name === column)?.kind;
  const ident = (column: string) => quoteIdent(column, dialect);
  const measureSql = (member: string) => {
    const m = columnOf(member);
    if (m.count) return 'count(*)';
    if (!m.agg || m.column === null) throw new Error(`${member} is not a measure`);
    return AGG_SQL[m.agg](ident(m.column));
  };
  const isMeasure = (member: string) => {
    const m = columnOf(member);
    return m.count || m.agg !== null;
  };

  const select: { expr: string; alias: string; keys: string[]; measure: boolean; member: string }[] = [];
  const add = (expr: string, keys: string[], measure: boolean, member: string) => {
    select.push({ expr, alias: `c${select.length}`, keys, measure, member });
  };
  const where: string[] = [];
  const having: string[] = [];

  (query.dimensions ?? []).forEach((d: string) => {
    const m = columnOf(d);
    add(ident(m.column as string), [d], false, d);
  });
  (query.timeDimensions ?? []).forEach((t: { dimension: string; granularity?: string; dateRange?: DateRange | string[] }) => {
    const m = columnOf(t.dimension);
    const col = ident(m.column as string);
    if (t.granularity) add(bucket(col, t.granularity, dialect), [`${t.dimension}.${t.granularity}`, t.dimension], false, t.dimension);
    const range = Array.isArray(t.dateRange)
      ? t.dateRange
      : t.dateRange ? periodRange(t.dateRange as DateRange, today) : null;
    if (range) where.push(...dateRange(col, range[0], range[1]));
  });
  (query.measures ?? []).forEach((name: string) => add(measureSql(name), [name], true, name));
  if (!select.length) throw new Error('The visual has no field to read');

  function dateRange(col: string, from?: string, to?: string): string[] {
    const out: string[] = [];
    if (from) out.push(`${col} >= ${literal(from, dialect)}`);
    if (to) out.push(isDay(to) ? `${col} < ${literal(nextDay(to), dialect)}` : `${col} <= ${literal(to, dialect)}`);
    return out;
  }

  // A filter's condition; `measures` tells where it may go.
  const condition = (f: any): { sql: string; measure: boolean } => {
    if (Array.isArray(f.and) || Array.isArray(f.or)) {
      const op = f.and ? 'AND' : 'OR';
      const parts = (f.and ?? f.or).map(condition);
      return { sql: `(${parts.map((p: any) => p.sql).join(` ${op} `)})`, measure: parts.some((p: any) => p.measure) };
    }
    const member: string = f.member ?? f.dimension;
    const measure = isMeasure(member);
    const m = columnOf(member);
    const x = measure ? measureSql(member) : ident(m.column as string);
    const num = measure || (m.column !== null && kindOf(m.column) === 'number');
    const values: string[] = (f.values ?? []).map(String);
    const lit = (v: string) => literal(v, dialect, num);
    const one = (sqlText: string) => ({ sql: sqlText, measure });
    // Several values: any of them (all of them for a negation), in parentheses.
    const each = (parts: string[], op: 'OR' | 'AND') => one(parts.length === 1 ? parts[0] : `(${parts.join(` ${op} `)})`);
    switch (f.operator) {
      case 'equals': return one(`${x} IN (${values.map(lit).join(', ')})`);
      case 'notEquals': return one(`${x} NOT IN (${values.map(lit).join(', ')})`);
      case 'contains': return each(values.map((v) => `lower(${x}) LIKE ${literal(`%${v.toLowerCase()}%`, dialect)}`), 'OR');
      case 'notContains': return each(values.map((v) => `lower(${x}) NOT LIKE ${literal(`%${v.toLowerCase()}%`, dialect)}`), 'AND');
      case 'startsWith': return each(values.map((v) => `${x} LIKE ${literal(`${v}%`, dialect)}`), 'OR');
      case 'endsWith': return each(values.map((v) => `${x} LIKE ${literal(`%${v}`, dialect)}`), 'OR');
      case 'gt': return one(`${x} > ${lit(values[0])}`);
      case 'gte': return one(`${x} >= ${lit(values[0])}`);
      case 'lt': return one(`${x} < ${lit(values[0])}`);
      case 'lte': return one(`${x} <= ${lit(values[0])}`);
      case 'set': return one(`${x} IS NOT NULL`);
      case 'notSet': return one(`${x} IS NULL`);
      case 'inDateRange': return one(dateRange(x, values[0], values[1]).join(' AND '));
      case 'notInDateRange': return one(`NOT (${dateRange(x, values[0], values[1]).join(' AND ')})`);
      case 'afterDate': return one(`${x} > ${literal(values[0], dialect)}`);
      case 'afterOrOnDate': return one(`${x} >= ${literal(values[0], dialect)}`);
      case 'beforeDate': return one(`${x} < ${literal(values[0], dialect)}`);
      case 'beforeOrOnDate': return one(dateRange(x, undefined, values[0])[0]);
      default: throw new Error(`The filter ${f.operator} is not available on a connection source`);
    }
  };
  (query.filters ?? []).forEach((f: any) => {
    const c = condition(f);
    (c.measure ? having : where).push(c.sql);
  });

  const grouped = select.filter((s) => !s.measure);
  const lines = [`SELECT ${select.map((s) => `${s.expr} AS ${s.alias}`).join(', ')}`];
  const from = source.table
    ? source.table
    // On lines of their own: a trailing `-- comment` must not swallow `) AS q`.
    : `(\n${(source.sql ?? '').trim().replace(/;\s*$/, '').trim()}\n) AS q`;
  lines.push(`FROM ${from}`);
  if (where.length) lines.push(`WHERE ${where.join(' AND ')}`);
  if (grouped.length) lines.push(`GROUP BY ${grouped.map((s) => s.expr).join(', ')}`);
  if (having.length) lines.push(`HAVING ${having.join(' AND ')}`);
  const order: [string, string][] = Array.isArray(query.order)
    ? query.order
    : Object.entries(query.order ?? {}) as [string, string][];
  const orderBy = order.map(([member, dir]) => {
    const s = select.find((x) => x.member === member);
    const expr = s ? s.alias : (isMeasure(member) ? measureSql(member) : ident(columnOf(member).column as string));
    return `${expr} ${String(dir).toLowerCase() === 'desc' ? 'DESC' : 'ASC'}`;
  });
  if (orderBy.length) lines.push(`ORDER BY ${orderBy.join(', ')}`);
  const limit = Math.min(Math.max(1, Number(query.limit) || 1000), MAX_SOURCE_ROWS);
  lines.push(`LIMIT ${limit}`);
  return { sql: lines.join('\n'), columns: select.map((s) => ({ alias: s.alias, keys: s.keys })) };
}
