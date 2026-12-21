import { readFileSync } from 'fs';
import { resolve } from 'path';
import { describe, expect, it } from 'vitest';

import {
  ALL_FUNCTIONS, apply, complete, functionsFor, tablesInScope,
} from '../pages/Explorer/sqlComplete';
import type { SqlTable } from '../pages/Explorer/sqlRunner';

const TABLES: SqlTable[] = [
  { table: 'public.orders', cubes: ['orders'], columns: ['id', 'region', 'amount'] },
  { table: 'public.users', cubes: ['users'], columns: ['id', 'name'] },
  { table: '`dfos`.`fiber_sites`', cubes: ['sites'], columns: ['`site_id`', '`kind`'] },
];

/** Completions with the caret at `|`. */
function at(sql: string, explicit = false, dialect?: string) {
  const caret = sql.indexOf('|');
  return complete(sql.replace('|', ''), caret, TABLES, dialect, explicit);
}
const labels = (sql: string, explicit = false, dialect?: string) => at(sql, explicit, dialect)?.items.map((i) => i.label) ?? [];

describe('SQL runner autocomplete', () => {
  it('inserts a column whose name is no plain identifier between quotes, shown without them', () => {
    const gem: SqlTable[] = [{ table: 'gem.production', cubes: [], columns: ['Data Year', 'Country/Area'] }];
    const sql = 'SELECT Da FROM gem.production';
    const done = complete(sql, 'SELECT Da'.length, gem, 'duck_db')!;
    expect(done.items.find((i) => i.label === 'Data Year')!.insert).toBe('"Data Year"');
    const mysql = complete(sql, 'SELECT Da'.length, gem, 'my_sql')!;
    expect(mysql.items.find((i) => i.label === 'Data Year')!.insert).toBe('`Data Year`');
    const dotted = complete('SELECT p.Cou FROM gem.production p', 'SELECT p.Cou'.length, gem, 'duck_db')!;
    expect(dotted.items.find((i) => i.label === 'Country/Area')!.insert).toBe('"Country/Area"');
  });

  it('offers the tables after FROM and JOIN', () => {
    expect(labels('SELECT * FROM |', true)).toEqual(['public.orders', 'public.users', 'dfos.fiber_sites']);
    expect(labels('SELECT * FROM ord|')).toEqual(['public.orders']);
    expect(labels('SELECT * FROM public.orders o JOIN us|')).toEqual(['public.users']);
    expect(labels('SELECT * FROM fib|')).toEqual(['dfos.fiber_sites']);
  });

  it('offers the tables of a schema after its name', () => {
    const c = at('SELECT * FROM dfos.|');
    expect(c?.items.map((i) => [i.label, i.insert])).toEqual([['fiber_sites', '`fiber_sites`']]);
  });

  it('offers the columns of a table after its alias or name', () => {
    expect(labels('SELECT o.| FROM public.orders o')).toEqual(['id', 'region', 'amount']);
    expect(labels('SELECT orders.re| FROM public.orders')).toEqual(['region']);
    expect(labels('SELECT s.| FROM dfos.fiber_sites AS s')).toEqual(['site_id', 'kind']);
    // the column goes in as the model writes it
    const c = at('SELECT s.ki| FROM dfos.fiber_sites AS s')!;
    expect(apply('SELECT s.ki FROM dfos.fiber_sites AS s', c, c.items[0]))
      .toEqual({ sql: 'SELECT s.`kind` FROM dfos.fiber_sites AS s', caret: 15 });
  });

  it('offers only the columns of the tables read, then keywords and functions', () => {
    const items = at('SELECT na| FROM public.users')!.items;
    expect(items[0]).toMatchObject({ label: 'name', kind: 'column', detail: 'public.users' });
    expect(items.map((i) => i.label)).not.toContain('region');
    // what starts with the word first, then what holds it
    const where = labels('SELECT * FROM public.orders WHERE re| ');
    expect(where.slice(0, 6)).toEqual(['region', 'replace()', 'reverse()', 'repeat()', 'regexp_replace()', 'regexp_match()']);
    expect(where).toContain('WHERE');
  });

  it('writes a function with its parenthesis open', () => {
    const c = at('SELECT coal|')!;
    const item = c.items.find((i) => i.kind === 'function')!;
    expect(apply('SELECT coal', c, item)).toEqual({ sql: 'SELECT coalesce(', caret: 16 });
  });

  it('spells ClickHouse functions as ClickHouse does', () => {
    expect(labels('SELECT toStartOfM|', false, 'click_house')).toEqual(['toStartOfMinute()', 'toStartOfMonth()']);
    expect(labels('SELECT toStartOfM|', false, 'postgres')).toEqual([]);
    expect(functionsFor('postgres')).toContain('date_trunc');
  });

  it('offers nothing inside a string or a comment, or with nothing typed', () => {
    expect(at("SELECT * FROM public.orders WHERE region = 'so|")).toBeNull();
    expect(at('SELECT 1 -- fro|')).toBeNull();
    expect(at('SELECT |')).toBeNull();
    expect(at('SELECT |', true)?.items.length).toBeGreaterThan(0);
  });

  it('knows the tables a statement reads by alias, name and last part', () => {
    const scope = tablesInScope('SELECT * FROM public.orders o, dfos.fiber_sites JOIN users ON true WHERE 1', TABLES);
    expect([...scope.keys()].sort()).toEqual(['dfos.fiber_sites', 'fiber_sites', 'o', 'orders', 'public.orders', 'users']);
  });

  it('offers no function the server would refuse', () => {
    const source = readFileSync(resolve(__dirname, '../../../../rust/cube/cubeserver/src/rbac/sql_runner.rs'), 'utf8');
    const block = /const FUNCTIONS: &\[&str\] = &\[([\s\S]*?)\];/.exec(source)![1];
    const allowed = new Set([...block.matchAll(/"([a-z0-9_]+)"/g)].map((m) => m[1]));
    expect(allowed.size).toBeGreaterThan(100);
    expect(ALL_FUNCTIONS.filter((f) => !allowed.has(f.toLowerCase()))).toEqual([]);
  });
});
