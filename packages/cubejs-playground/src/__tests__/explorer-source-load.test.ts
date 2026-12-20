import { describe, expect, it } from 'vitest';

import { makeLoader } from '../pages/Explorer/sourceLoad';
import { Source } from '../pages/Explorer/sources';

const wells: Source = {
  id: 'a',
  name: 'Wells',
  connection: 'bossa_sfdb',
  table: 'public.wells',
  columns: [{ name: 'bacia', kind: 'text' }, { name: 'valor', kind: 'number' }, { name: 'dt', kind: 'time' }],
};

type Call = { url: string; init: RequestInit; body: any };

/** A fetch that answers by URL, recording each call. */
function fakeFetch(answer: (url: string, body: any, n: number) => { status?: number; body: any }) {
  const calls: Call[] = [];
  const doFetch = async (url: string, init: RequestInit) => {
    const body = init.body ? JSON.parse(String(init.body)) : null;
    calls.push({ url, init, body });
    const a = answer(url, body, calls.length);
    return new Response(JSON.stringify(a.body), { status: a.status ?? 200, headers: { 'Content-Type': 'application/json' } });
  };
  return { calls, doFetch };
}

const tables = { connection: 'bossa_sfdb', dialect: 'click_house', restricted: true, tables: [] };

describe('the dashboard loader', () => {
  it('reads a source through the SQL runner of its connection, in the dashboard workspace', async () => {
    const { calls, doFetch } = fakeFetch((url) => (url.endsWith('/sql-tables')
      ? { body: tables }
      : { body: { columns: ['c1', 'c0'], rows: [['12.5', 'Campos'], ['3', 'Santos']] } }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    const rows = await load({ dimensions: ['src_a.bacia'], measures: ['src_a.valor__sum'], limit: 1000 });
    expect(rows).toEqual([
      { 'src_a.bacia': 'Campos', 'src_a.valor__sum': '12.5' },
      { 'src_a.bacia': 'Santos', 'src_a.valor__sum': '3' },
    ]);
    const run = calls.find((c) => c.url === '/cube/v1/connections/bossa_sfdb/sql')!;
    expect(run.body.limit).toBe(1000);
    expect(run.body.sql).toContain('FROM public.wells');
    expect((run.init.headers as Record<string, string>)['X-Cube-Workspace']).toBe('w9');
    expect((calls[0].init.headers as Record<string, string>)['X-Cube-Workspace']).toBe('w9');
  });

  it('reads the answer whatever case the database gives the aliases', async () => {
    // Snowflake folds unquoted names to upper case.
    const { doFetch } = fakeFetch((url) => (url.endsWith('/sql-tables')
      ? { body: { ...tables, dialect: 'snowflake' } }
      : { body: { columns: ['C0', 'C1'], rows: [['Campos', '12.5']] } }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    expect(await load({ dimensions: ['src_a.bacia'], measures: ['src_a.valor__sum'] })).toEqual([
      { 'src_a.bacia': 'Campos', 'src_a.valor__sum': '12.5' },
    ]);
  });

  it('asks the dialect of a connection once', async () => {
    const { calls, doFetch } = fakeFetch((url) => (url.endsWith('/sql-tables')
      ? { body: tables }
      : { body: { columns: ['c0'], rows: [['Campos']] } }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    await Promise.all([load({ dimensions: ['src_a.bacia'] }), load({ dimensions: ['src_a.bacia'], limit: 5 })]);
    expect(calls.filter((c) => c.url.endsWith('/sql-tables'))).toHaveLength(1);
  });

  it('keys a bucketed time as /load does', async () => {
    const { doFetch } = fakeFetch((url) => (url.endsWith('/sql-tables')
      ? { body: tables }
      : { body: { columns: ['c0', 'c1'], rows: [['2024-07-01 00:00:00', '4']] } }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    const rows = await load({ measures: ['src_a.__count'], timeDimensions: [{ dimension: 'src_a.dt', granularity: 'month' }] });
    expect(rows).toEqual([{ 'src_a.dt.month': '2024-07-01 00:00:00', 'src_a.dt': '2024-07-01 00:00:00', 'src_a.__count': '4' }]);
  });

  it('a cube query still goes to /load', async () => {
    const { calls, doFetch } = fakeFetch(() => ({ body: { data: [{ 'Orders.count': '3' }] } }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    expect(await load({ measures: ['Orders.count'] })).toEqual([{ 'Orders.count': '3' }]);
    expect(calls.map((c) => c.url)).toEqual(['/cube/v1/load']);
  });

  it('waits while the query is still running', async () => {
    const { calls, doFetch } = fakeFetch((url, _b, n) => {
      if (url.endsWith('/sql-tables')) return { body: tables };
      return n < 4 ? { status: 400, body: { error: 'The query is still running, try again' } } : { body: { columns: ['c0'], rows: [['x']] } };
    });
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells], doFetch, waitMs: 0 });
    expect(await load({ dimensions: ['src_a.bacia'] })).toEqual([{ 'src_a.bacia': 'x' }]);
    expect(calls.filter((c) => c.url.endsWith('/sql'))).toHaveLength(3);
  });

  it('a_refused_source_fails_only_its_visual', async () => {
    const gone: Source = { ...wells, id: 'g', connection: 'old_db' };
    const { doFetch } = fakeFetch((url) => {
      if (url.includes('/old_db/')) return { status: 404, body: { error: 'No connection named old_db in the organization of this workspace' } };
      if (url.endsWith('/sql-tables')) return { body: tables };
      if (url.endsWith('/sql')) return { status: 403, body: { error: 'You may not read the column valor of public.wells' } };
      return { body: { data: [{ 'Orders.count': '3' }] } };
    });
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells, gone], doFetch, waitMs: 0 });
    await expect(load({ measures: ['src_a.valor__sum'] })).rejects.toThrow('You may not read the column valor of public.wells');
    await expect(load({ dimensions: ['src_g.bacia'] })).rejects.toThrow('No connection named old_db');
    await expect(load({ measures: ['Orders.count'] })).resolves.toEqual([{ 'Orders.count': '3' }]);
  });

  it('a visual reads one source', async () => {
    const other: Source = { ...wells, id: 'b', name: 'Other' };
    const { doFetch } = fakeFetch(() => ({ body: tables }));
    const load = makeLoader({ basePath: '/cube', workspaceId: 'w9', sources: [wells, other], doFetch, waitMs: 0 });
    await expect(load({ dimensions: ['src_a.bacia', 'src_b.bacia'] })).rejects.toThrow('A visual reads one source: remove the fields of Other');
    await expect(load({ dimensions: ['src_a.bacia'], measures: ['Orders.count'] })).rejects.toThrow('A visual reads one source');
    await expect(load({ dimensions: ['src_zz.bacia'] })).rejects.toThrow('This dashboard has no source zz');
  });
});
