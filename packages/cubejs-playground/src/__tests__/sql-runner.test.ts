// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  cellText, fetchSqlTables, quoteColumn, runSql, sqlRunnerPath, starterSql,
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

  it("quotes the columns whose names are no plain identifiers, in the dialect's quotes", () => {
    const gem = { table: 'gem.oil_gas_extraction_tracker_field_level_production_data', cubes: [], columns: ['Unit ID', 'Country/Area', 'id', '"Unit Name"', 'say "hi"'] };
    expect(starterSql(gem, 'gem', 'duck_db')).toBe(
      'SELECT\n  "Unit ID",\n  "Country/Area",\n  id,\n  "Unit Name",\n  "say ""hi"""\nFROM gem.oil_gas_extraction_tracker_field_level_production_data\nLIMIT 100',
    );
    expect(starterSql({ table: 'shop.orders', cubes: [], columns: ['Order Date', '`id`'] }, 'mysql', 'my_sql'))
      .toBe('SELECT\n  `Order Date`,\n  `id`\nFROM shop.orders\nLIMIT 100');
    expect(quoteColumn('Data Year', 'big_query')).toBe('`Data Year`');
    expect(quoteColumn('Data Year', undefined)).toBe('"Data Year"');
    // A name that starts with a digit is no identifier either.
    expect(quoteColumn('2024', 'postgres')).toBe('"2024"');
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

describe('SQL runner: starting statements on an Azure Storage account', () => {
  const entry = (table: string, columns: string[]) => ({ table, cubes: [], columns, modeled: false });

  it('reads a folder of Parquet files as rows', () => {
    expect(starterSql(entry('curated.metadata/', ['a.parquet', 'b.parquet']), 'azurestorage'))
      .toBe("SELECT *\nFROM azureBlobStorage('curated', 'metadata/*.parquet', 'Parquet')\nLIMIT 100");
  });

  it('lists the files of any other folder, at every level, with blob_ls', () => {
    expect(starterSql(entry('curated._pipeline/', ['pipeline.tgz', 'state.tgz']), 'azurestorage'))
      .toBe("SELECT path, size, last_modified\nFROM blob_ls('curated', '_pipeline/')\nORDER BY path\nLIMIT 100");
    expect(starterSql(entry('curated.h5/', ['das_a/', 'das_b/']), 'azurestorage'))
      .toBe("SELECT path, size, last_modified\nFROM blob_ls('curated', 'h5/')\nORDER BY path\nLIMIT 100");
  });

  it('opens an HDF5 file with h5_ls, quoting as ClickHouse does', () => {
    expect(starterSql(entry("data.it's.h5", ['size']), 'azurestorage'))
      .toBe("SELECT path, kind, shape, dtype, attributes\nFROM h5_ls('data', 'it''s.h5')");
  });

  it('keeps the columns of a table on any other connection', () => {
    expect(starterSql(entry('public.orders', ['id']), 'postgres')).toBe('SELECT\n  id\nFROM public.orders\nLIMIT 100');
  });
});
