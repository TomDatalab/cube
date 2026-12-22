// Autocomplete of the SQL runner: what may come at the caret, from the
// tables and columns the user may read (the server's RBAC already narrowed
// them), the SQL keywords and the functions the server lets run.

import { quoteColumn, SqlTable } from './sqlRunner';

export type CompletionKind = 'table' | 'column' | 'keyword' | 'function';

export type Completion = {
  label: string;
  /** What replaces the word at the caret. */
  insert: string;
  kind: CompletionKind;
  /** The table of a column, the schema of a table. */
  detail?: string;
};

export type Completions = {
  /** The text from `from` to `to` is replaced by the chosen `insert`. */
  from: number;
  to: number;
  items: Completion[];
  /** Tables only: the caret follows FROM or JOIN. */
  kind: 'table' | 'column' | 'any';
};

export const KEYWORDS = [
  'SELECT', 'FROM', 'WHERE', 'GROUP BY', 'ORDER BY', 'HAVING', 'LIMIT', 'OFFSET',
  'JOIN', 'LEFT JOIN', 'RIGHT JOIN', 'INNER JOIN', 'FULL JOIN', 'CROSS JOIN', 'ON', 'USING',
  'AS', 'AND', 'OR', 'NOT', 'IN', 'IS NULL', 'IS NOT NULL', 'LIKE', 'ILIKE', 'BETWEEN',
  'DISTINCT', 'CASE', 'WHEN', 'THEN', 'ELSE', 'END', 'WITH', 'UNION ALL', 'UNION',
  'ASC', 'DESC', 'NULLS FIRST', 'NULLS LAST', 'OVER', 'PARTITION BY', 'CAST', 'NULL',
  'TRUE', 'FALSE', 'EXISTS',
];

// Every name below is in the server's allowlist (FUNCTIONS in
// cubeserver/src/rbac/sql_runner.rs), lower-cased; a test keeps it so.
const COMMON_FUNCTIONS = [
  'count', 'sum', 'avg', 'min', 'max', 'coalesce', 'nullif', 'greatest', 'least',
  'abs', 'round', 'floor', 'ceil', 'sqrt', 'power', 'exp', 'ln', 'log', 'mod',
  'lower', 'upper', 'length', 'trim', 'ltrim', 'rtrim', 'substring', 'replace', 'concat',
  'position', 'reverse', 'repeat', 'left', 'right', 'lpad', 'rpad',
  'row_number', 'rank', 'dense_rank', 'lag', 'lead', 'first_value', 'last_value', 'ntile',
  'now', 'current_date', 'current_timestamp',
];

const SQL_FUNCTIONS = [
  'stddev', 'variance', 'median', 'percentile_cont', 'percentile_disc', 'mode', 'string_agg',
  'array_agg', 'bool_and', 'bool_or', 'trunc', 'sign', 'char_length', 'btrim', 'substr',
  'concat_ws', 'strpos', 'split_part', 'initcap', 'starts_with', 'regexp_replace',
  'regexp_match', 'md5', 'to_char', 'to_number', 'to_date', 'to_timestamp', 'date_trunc',
  'date_part', 'age', 'make_date', 'percent_rank', 'cume_dist', 'nth_value', 'cardinality',
  'array_length', 'any_value', 'approx_count_distinct', 'datediff', 'dateadd', 'ifnull', 'nvl',
];

// ClickHouse: its own spelling matters (`toStartOfMonth`, not `tostartofmonth`).
const CLICKHOUSE_FUNCTIONS = [
  'uniq', 'uniqExact', 'quantile', 'median', 'argMax', 'argMin', 'groupArray', 'groupUniqArray',
  'any_value',
  'if', 'ifNull', 'isNull', 'toString', 'lowerUTF8', 'upperUTF8', 'toInt32', 'toInt64',
  'toUInt32', 'toUInt64', 'toFloat64', 'toDecimal64', 'toNullable', 'assumeNotNull',
  'toDate', 'toDateTime', 'toYear', 'toQuarter', 'toMonth', 'toDayOfMonth', 'toDayOfWeek',
  'toDayOfYear', 'toHour', 'toMinute', 'toStartOfMinute', 'toStartOfHour', 'toStartOfDay',
  'toStartOfWeek', 'toStartOfMonth', 'toStartOfQuarter', 'toStartOfYear', 'formatDateTime',
  'dateDiff', 'date_add', 'date_sub', 'date_trunc', 'log2', 'log10', 'trunc', 'sign', 'substr', 'concat_ws', 'md5',
];

/** The functions offered on a connection of `dialect`. */
export function functionsFor(dialect: string | undefined): string[] {
  const own = dialect === 'click_house' ? CLICKHOUSE_FUNCTIONS : SQL_FUNCTIONS;
  return [...new Set([...COMMON_FUNCTIONS, ...own])];
}

/** Every function any dialect offers, for the test against the server. */
export const ALL_FUNCTIONS = [...new Set([...COMMON_FUNCTIONS, ...SQL_FUNCTIONS, ...CLICKHOUSE_FUNCTIONS])];

/** A name without its quotes, lower-cased: `"Orders"` and `orders` meet. */
export const bare = (name: string) => name.replace(/[`"[\]]/g, '').toLowerCase();

/** The parts of a table name as written: `dfos`.`x` → ['dfos', 'x']. */
function parts(name: string): string[] {
  return name.split('.').map(bare);
}

const IDENT = '(?:`[^`]*`|"[^"]*"|[A-Za-z_][A-Za-z0-9_$]*)';
const QUALIFIED = `${IDENT}(?:\\s*\\.\\s*${IDENT})*`;
const NOT_ALIAS = new Set([
  'where', 'group', 'order', 'having', 'limit', 'offset', 'join', 'left', 'right', 'inner',
  'full', 'cross', 'on', 'using', 'union', 'final', 'settings', 'format', 'natural', 'outer',
]);

/**
 * The tables the statement reads, by every name it may use for them: its
 * alias, its own name, its last part. Only tables of `tables`.
 */
export function tablesInScope(sql: string, tables: SqlTable[]): Map<string, SqlTable> {
  const scope = new Map<string, SqlTable>();
  const add = (name: string, alias: string | undefined) => {
    const written = parts(name.replace(/\s+/g, ''));
    const table = tables.find((t) => {
      const own = parts(t.table);
      return own.length >= written.length
        && own.slice(own.length - written.length).join('.') === written.join('.');
    });
    if (!table) {
      return;
    }
    scope.set(written.join('.'), table);
    scope.set(written[written.length - 1], table);
    const bareAlias = alias && bare(alias);
    if (bareAlias && !NOT_ALIAS.has(bareAlias)) {
      scope.set(bareAlias, table);
    }
  };
  const item = new RegExp(`^\\s*(${QUALIFIED})(?:\\s+(?:as\\s+)?(${IDENT}))?`, 'i');
  const re = /\b(from|join)\s+/gi;
  let match: RegExpExecArray | null;
  // eslint-disable-next-line no-cond-assign
  while ((match = re.exec(sql))) {
    const rest = sql.slice(match.index + match[0].length);
    if (match[1].toLowerCase() === 'join') {
      const one = item.exec(rest);
      if (one) {
        add(one[1], one[2]);
      }
      continue;
    }
    // FROM a, b AS x, c: up to the next clause
    const end = rest.search(/\b(?:where|group|order|having|limit|join|left|right|inner|full|cross|natural|union|on|using|settings|format)\b|[();]/i);
    for (const piece of (end < 0 ? rest : rest.slice(0, end)).split(',')) {
      const one = item.exec(piece);
      if (one) {
        add(one[1], one[2]);
      }
    }
  }
  return scope;
}

/** How a column shows in the list: without its quotes. */
const shown = (name: string) => name.replace(/^[`"](.*)[`"]$/, '$1');

function rank(items: Completion[], prefix: string): Completion[] {
  const p = bare(prefix);
  if (!p) {
    return items;
  }
  const starts = items.filter((i) => bare(i.label).startsWith(p));
  const contains = items.filter((i) => !bare(i.label).startsWith(p) && bare(i.label).includes(p));
  return [...starts, ...contains];
}

function unique(items: Completion[]): Completion[] {
  const seen = new Set<string>();
  return items.filter((i) => {
    const key = `${i.kind}:${i.insert}`;
    if (seen.has(key)) {
      return false;
    }
    seen.add(key);
    return true;
  });
}

const MAX_ITEMS = 50;

/**
 * What may come at `caret` in `sql`. `explicit` (Ctrl+Space) offers even
 * with no word typed yet.
 */
export function complete(
  sql: string,
  caret: number,
  tables: SqlTable[],
  dialect?: string,
  explicit = false,
): Completions | null {
  const before = sql.slice(0, caret);
  // inside a string literal or a comment: nothing to offer
  if (((before.match(/'/g) || []).length % 2 === 1) || /--[^\n]*$/.test(before)) {
    return null;
  }
  const word = /[`"]?[A-Za-z0-9_$]*$/.exec(before)![0];
  const from = caret - word.length;
  const head = before.slice(0, from);

  // `qualifier.` before the word: a table's columns, or a schema's tables
  const qualified = new RegExp(`(${QUALIFIED})\\s*\\.\\s*$`).exec(head);
  if (qualified) {
    const qualifier = parts(qualified[1].replace(/\s+/g, ''));
    const scope = tablesInScope(sql, tables);
    const table = scope.get(qualifier.join('.')) ?? scope.get(qualifier[qualifier.length - 1]);
    if (table && !/\b(?:from|join)\s+[^\s]*$/i.test(head)) {
      const items = table.columns.map((c): Completion => ({
        label: shown(c), insert: quoteColumn(c, dialect), kind: 'column', detail: table.table,
      }));
      return { from, to: caret, kind: 'column', items: rank(items, word).slice(0, MAX_ITEMS) };
    }
    // a schema: its tables, by their last part
    const items = tables
      .filter((t) => {
        const own = parts(t.table);
        return own.length > qualifier.length
          && own.slice(0, qualifier.length).join('.') === qualifier.join('.');
      })
      .map((t): Completion => {
        const written = t.table.split('.');
        const last = written[written.length - 1];
        return { label: shown(last), insert: last, kind: 'table', detail: t.unavailable ?? t.cubes.join(', ') };
      });
    return items.length
      ? { from, to: caret, kind: 'table', items: rank(items, word).slice(0, MAX_ITEMS) }
      : null;
  }

  if (!word && !explicit) {
    return null;
  }

  // after FROM or JOIN (or a comma among them): a table
  if (/\b(?:from|join)\s+$/i.test(head) || /\bfrom\s+[^;()]*,\s*$/i.test(head) && !/\b(?:where|group|order|having|limit)\b[^;()]*$/i.test(head)) {
    const items = tables.map((t): Completion => ({
      label: t.table.split('.').map(shown).join('.'),
      insert: t.table,
      kind: 'table',
      detail: t.unavailable ?? t.cubes.join(', '),
    }));
    return { from, to: caret, kind: 'table', items: rank(items, word).slice(0, MAX_ITEMS) };
  }

  // anywhere else: the columns of the tables read (of every table while
  // none is), the functions, the keywords
  const scope = [...new Set(tablesInScope(sql, tables).values())];
  const columns = (scope.length ? scope : tables).flatMap((t) => t.columns.map((c): Completion => ({
    label: shown(c), insert: quoteColumn(c, dialect), kind: 'column', detail: t.table,
  })));
  const functions = functionsFor(dialect).map((f): Completion => ({
    label: `${f}()`, insert: `${f}(`, kind: 'function',
  }));
  const keywords = KEYWORDS.map((k): Completion => ({ label: k, insert: k, kind: 'keyword' }));
  const tableNames = scope.length ? [] : tables.map((t): Completion => ({
    label: t.table.split('.').map(shown).join('.'), insert: t.table, kind: 'table', detail: t.cubes.join(', '),
  }));
  const items = rank(unique([...columns, ...keywords, ...functions, ...tableNames]), word)
    // a word typed whole is not offered back alone
    .filter((i) => !(word && bare(i.insert) === bare(word) && i.kind !== 'function'));
  return items.length ? { from, to: caret, kind: 'any', items: items.slice(0, MAX_ITEMS) } : null;
}

/** `sql` with the completion `item` put in place, and where the caret goes. */
export function apply(sql: string, completions: Completions, item: Completion): { sql: string; caret: number } {
  const next = sql.slice(0, completions.from) + item.insert + sql.slice(completions.to);
  return { sql: next, caret: completions.from + item.insert.length };
}
