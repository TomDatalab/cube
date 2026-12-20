import { describe, expect, it } from 'vitest';

import { compileSourceQuery, literal, quoteIdent, unquote } from '../pages/Explorer/sourceSql';
import { Source } from '../pages/Explorer/sources';

const wells: Source = {
  id: 'a',
  name: 'Wells',
  connection: 'bossa_sfdb',
  table: 'public.wells',
  columns: [
    { name: 'bacia', kind: 'text' },
    { name: 'valor', kind: 'number' },
    { name: 'dt', kind: 'time' },
    { name: 'Nome Poço', kind: 'text' },
  ],
};

const bars = {
  measures: ['src_a.valor__sum'],
  dimensions: ['src_a.bacia'],
  order: { 'src_a.valor__sum': 'desc' },
  limit: 1000,
};

const today = new Date(2026, 11, 19);

describe('compileSourceQuery', () => {
  it('a bar chart on postgres', () => {
    const { sql, columns } = compileSourceQuery(wells, 'postgres', bars);
    expect(sql).toBe([
      'SELECT bacia AS c0, sum(valor) AS c1',
      'FROM public.wells',
      'GROUP BY bacia',
      'ORDER BY c1 DESC',
      'LIMIT 1000',
    ].join('\n'));
    expect(columns).toEqual([{ alias: 'c0', keys: ['src_a.bacia'] }, { alias: 'c1', keys: ['src_a.valor__sum'] }]);
  });

  it('a monthly series in the last 30 days, per dialect', () => {
    const query = {
      measures: ['src_a.__count'],
      timeDimensions: [{ dimension: 'src_a.dt', granularity: 'month', dateRange: 'Last 30 days' }],
      order: { 'src_a.dt': 'asc' },
      limit: 1000,
    };
    const where = "WHERE dt >= '2026-11-20' AND dt < '2026-12-20'";
    const bucket = (d: string) => compileSourceQuery(wells, d, query, today).sql.split('\n')[0];
    expect(bucket('postgres')).toBe("SELECT date_trunc('month', dt) AS c0, count(*) AS c1");
    expect(bucket('snowflake')).toBe("SELECT date_trunc('month', dt) AS c0, count(*) AS c1");
    expect(bucket('duck_db')).toBe("SELECT date_trunc('month', dt) AS c0, count(*) AS c1");
    expect(bucket('click_house')).toBe('SELECT toStartOfMonth(dt) AS c0, count(*) AS c1');
    expect(bucket('big_query')).toBe('SELECT date_trunc(dt, MONTH) AS c0, count(*) AS c1');
    expect(bucket('my_sql')).toBe("SELECT concat(year(dt), '-', lpad(month(dt), 2, '0'), '-01') AS c0, count(*) AS c1");
    expect(bucket('hive')).toBe("SELECT trunc(dt, 'MM') AS c0, count(*) AS c1");
    expect(bucket('sqlite')).toBe("SELECT date(dt, 'start of month') AS c0, count(*) AS c1");
    const pg = compileSourceQuery(wells, 'postgres', query, today);
    expect(pg.sql).toContain(where);
    expect(pg.sql).toContain("GROUP BY date_trunc('month', dt)");
    expect(pg.sql).toContain('ORDER BY c0 ASC');
    // The row key of a bucketed time carries its granularity, as /load's does.
    expect(pg.columns[0]).toEqual({ alias: 'c0', keys: ['src_a.dt.month', 'src_a.dt'] });
  });

  it('weeks and quarters', () => {
    const q = (g: string) => ({ measures: ['src_a.__count'], timeDimensions: [{ dimension: 'src_a.dt', granularity: g }] });
    const first = (d: string, g: string) => compileSourceQuery(wells, d, q(g)).sql.split('\n')[0];
    expect(first('click_house', 'week')).toBe('SELECT toStartOfWeek(dt, 1) AS c0, count(*) AS c1');
    expect(first('big_query', 'week')).toBe('SELECT date_trunc(dt, WEEK(MONDAY)) AS c0, count(*) AS c1');
    expect(first('my_sql', 'week')).toBe('SELECT date_sub(date(dt), INTERVAL (dayofweek(dt) + 5) % 7 DAY) AS c0, count(*) AS c1');
    expect(first('my_sql', 'quarter')).toBe("SELECT concat(year(dt), '-', lpad((quarter(dt) - 1) * 3 + 1, 2, '0'), '-01') AS c0, count(*) AS c1");
    expect(() => compileSourceQuery(wells, 'sqlite', q('quarter'))).toThrow('Quarters are not available on SQLite');
  });

  it('quotes_odd_identifiers', () => {
    expect(quoteIdent('bacia', 'postgres')).toBe('bacia');
    expect(quoteIdent('Nome Poço', 'postgres')).toBe('"Nome Poço"');
    expect(quoteIdent('Bacia', 'postgres')).toBe('"Bacia"');
    expect(quoteIdent('a"b', 'postgres')).toBe('"a""b"');
    expect(quoteIdent('Nome Poço', 'my_sql')).toBe('`Nome Poço`');
    expect(quoteIdent('a`b', 'big_query')).toBe('`a``b`');
    expect(quoteIdent('"Já"', 'postgres')).toBe('"Já"');
    // A name the model already quotes, in any quote, stays as written.
    expect(quoteIdent('`event_id`', 'click_house')).toBe('`event_id`');
    expect(unquote('`event_id`')).toBe('event_id');
    expect(unquote('"Nome ""x"""')).toBe('Nome "x"');
    expect(unquote('[a b]')).toBe('a b');
    expect(unquote('plain')).toBe('plain');
    const { sql } = compileSourceQuery(wells, 'postgres', { dimensions: ['src_a.Nome Poço'], limit: 10 });
    expect(sql).toBe('SELECT "Nome Poço" AS c0\nFROM public.wells\nGROUP BY "Nome Poço"\nLIMIT 10');
  });

  it('escapes_quotes_in_values', () => {
    expect(literal("D'Ávila", 'postgres')).toBe("'D''Ávila'");
    const { sql } = compileSourceQuery(wells, 'postgres', {
      ...bars, filters: [{ member: 'src_a.bacia', operator: 'equals', values: ["D'Ávila", 'Campos'] }],
    });
    expect(sql).toContain("WHERE bacia IN ('D''Ávila', 'Campos')");
  });

  it('refuses backslashes only where the runner does', () => {
    const query = { ...bars, filters: [{ member: 'src_a.bacia', operator: 'equals', values: ['a\\b'] }] };
    expect(() => compileSourceQuery(wells, 'click_house', query)).toThrow('This connection does not accept backslashes in values');
    expect(compileSourceQuery(wells, 'postgres', query).sql).toContain("IN ('a\\b')");
  });

  it('every filter the dashboard makes', () => {
    const run = (filters: any[]) => compileSourceQuery(wells, 'postgres', { ...bars, filters }, today).sql;
    expect(run([{ member: 'src_a.bacia', operator: 'notEquals', values: ['x'] }])).toContain("WHERE bacia NOT IN ('x')");
    expect(run([{ member: 'src_a.valor', operator: 'equals', values: ['3', '4.5'] }])).toContain('WHERE valor IN (3, 4.5)');
    expect(run([{ member: 'src_a.bacia', operator: 'contains', values: ['Cam'] }])).toContain("WHERE lower(bacia) LIKE '%cam%'");
    expect(run([{ member: 'src_a.valor', operator: 'gte', values: ['10'] }, { member: 'src_a.valor', operator: 'lte', values: ['20'] }]))
      .toContain('WHERE valor >= 10 AND valor <= 20');
    expect(run([{ member: 'src_a.bacia', operator: 'set' }])).toContain('WHERE bacia IS NOT NULL');
    expect(run([{ member: 'src_a.bacia', operator: 'notSet' }])).toContain('WHERE bacia IS NULL');
    expect(run([{ member: 'src_a.dt', operator: 'inDateRange', values: ['2024-01-01', '2024-01-31'] }]))
      .toContain("WHERE dt >= '2024-01-01' AND dt < '2024-02-01'");
    expect(run([{ member: 'src_a.dt', operator: 'afterOrOnDate', values: ['2024-01-01'] }])).toContain("WHERE dt >= '2024-01-01'");
    expect(run([{ member: 'src_a.dt', operator: 'beforeOrOnDate', values: ['2024-01-31'] }])).toContain("WHERE dt < '2024-02-01'");
    expect(run([{ or: [
      { member: 'src_a.bacia', operator: 'equals', values: ['Campos'] },
      { and: [{ member: 'src_a.bacia', operator: 'equals', values: ['Santos'] }, { member: 'src_a.valor', operator: 'gt', values: ['1'] }] },
    ] }])).toContain("WHERE (bacia IN ('Campos') OR (bacia IN ('Santos') AND valor > 1))");
    // A measure's filter goes after the grouping.
    expect(run([{ member: 'src_a.valor__sum', operator: 'gt', values: ['100'] }])).toContain('GROUP BY bacia\nHAVING sum(valor) > 100');
  });

  it('every aggregation', () => {
    const { sql } = compileSourceQuery(wells, 'postgres', {
      measures: ['src_a.valor__avg', 'src_a.valor__min', 'src_a.valor__max', 'src_a.bacia__count', 'src_a.bacia__count_distinct'],
    });
    expect(sql.split('\n')[0]).toBe(
      'SELECT avg(valor) AS c0, min(valor) AS c1, max(valor) AS c2, count(bacia) AS c3, count(DISTINCT bacia) AS c4',
    );
    expect(sql).not.toContain('GROUP BY');
  });

  it('a SQL source is read as a subquery', () => {
    const src: Source = { ...wells, table: undefined, sql: 'SELECT bacia, valor FROM wells;  \n', columns: wells.columns.slice(0, 2) };
    const { sql } = compileSourceQuery(src, 'postgres', bars);
    expect(sql).toContain('FROM (\nSELECT bacia, valor FROM wells\n) AS q\n');
  });

  it('a period with no time field filters on the chart filter field', () => {
    const { sql } = compileSourceQuery(wells, 'postgres', {
      ...bars, timeDimensions: [{ dimension: 'src_a.dt', dateRange: 'This year' }],
    }, today);
    expect(sql).toContain("WHERE dt >= '2026-01-01' AND dt < '2027-01-01'");
    expect(sql.split('\n')[0]).toBe('SELECT bacia AS c0, sum(valor) AS c1');
  });

  it('caps the rows and refuses what it cannot read', () => {
    expect(compileSourceQuery(wells, 'postgres', { ...bars, limit: 50000 }).sql).toMatch(/LIMIT 10000$/);
    expect(() => compileSourceQuery(wells, 'ms_sql', bars)).toThrow('Dashboards cannot read ms_sql connections yet');
    expect(() => compileSourceQuery(wells, 'postgres', { dimensions: ['src_a.nope'] })).toThrow('Wells has no column nope');
    expect(() => compileSourceQuery(wells, 'postgres', { dimensions: ['Orders.status'] })).toThrow('A visual reads one source');
  });

  it('review fixes', () => {
    // I3: a trailing line comment does not swallow the closing parenthesis.
    const src: Source = { ...wells, table: undefined, sql: 'SELECT bacia, valor FROM wells -- note', columns: wells.columns.slice(0, 2) };
    expect(compileSourceQuery(src, 'postgres', bars).sql).toContain('FROM (\nSELECT bacia, valor FROM wells -- note\n) AS q\n');
    // I4: reserved words are quoted.
    expect(quoteIdent('order', 'postgres')).toBe('"order"');
    expect(quoteIdent('user', 'my_sql')).toBe('`user`');
    expect(quoteIdent('group', 'click_house')).toBe('"group"');
    expect(quoteIdent('bacia', 'postgres')).toBe('bacia');
    // I5: Redshift reads a backslash as an escape too.
    expect(() => literal('a\\b', 'redshift')).toThrow('This connection does not accept backslashes in values');
    // M1: only known groupings reach the SQL.
    const evil = { measures: ['src_a.__count'], timeDimensions: [{ dimension: 'src_a.dt', granularity: "month', dt) --" }] };
    expect(() => compileSourceQuery(wells, 'postgres', evil)).toThrow('Unknown time grouping');
  });
});
