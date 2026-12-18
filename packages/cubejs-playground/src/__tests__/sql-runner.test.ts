// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  cellText, fetchSqlTables, runSql, sqlRunnerPath, starterSql,
} from '../pages/Explorer/sqlRunner';

describe('SQL runner client', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    window.localStorage.clear();
  });

  it('lives under the Playground of the Data Explorer', () => {
    expect(sqlRunnerPath('sofia db')).toBe('/explorer/playground/sql/sofia%20db');
  });

  it('starts a SELECT with the columns the user may read', () => {
    expect(starterSql({ table: 'public.orders', cubes: ['orders'], columns: ['id', 'region'] }))
      .toBe('SELECT\n  id,\n  region\nFROM public.orders\nLIMIT 100');
  });

  it('shows cells as text, null included', () => {
    expect(cellText(null)).toBe('null');
    expect(cellText(3)).toBe('3');
    expect(cellText({ a: 1 })).toBe('{"a":1}');
  });

  it('posts the statement to the connection and surfaces the server refusal', async () => {
    const fetch = vi.fn().mockResolvedValue({
      ok: false,
      status: 403,
      json: async () => ({ error: 'Permission denied: the table secret is not in the data model available to you on this connection' }),
    });
    vi.stubGlobal('fetch', fetch);

    await expect(runSql('/cube/', 'default', 'SELECT * FROM secret')).rejects.toThrow(/Permission denied/);
    const [url, init] = fetch.mock.calls[0];
    expect(url).toBe('/cube/v1/connections/default/sql');
    expect(init.method).toBe('POST');
    expect(JSON.parse(init.body)).toEqual({ sql: 'SELECT * FROM secret' });
    expect(init.headers['Content-Type']).toBe('application/json');
  });

  it('reads the tables of a connection', async () => {
    const body = { connection: 'default', dialect: 'postgres', restricted: true, tables: [] };
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, status: 200, json: async () => body }));
    await expect(fetchSqlTables('', 'default')).resolves.toEqual(body);
  });
});
