// @vitest-environment jsdom
import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import {
  currentKey, draftKey, nextName, SAVE_DELAY_MS, SavedQueries, SavedQueriesApi,
} from '../pages/Explorer/savedQueries';
import { createSqlQuery, fetchSqlConnections, SavedSqlQuery, updateSqlQuery } from '../pages/Explorer/sqlRunner';

// A server keeping statements in memory, with every call recorded.
function fakeServer(initial: SavedSqlQuery[] = []) {
  let clock = 0;
  const stamp = () => new Date(Date.UTC(2026, 0, 1, 0, 0, clock++)).toISOString();
  const rows = new Map(initial.map((q) => [q.id, q]));
  const calls: string[] = [];
  let next = 1;
  const api: SavedQueriesApi = {
    list: vi.fn(async (connection: string) => {
      calls.push(`list ${connection}`);
      return [...rows.values()].filter((q) => q.connection === connection);
    }),
    create: vi.fn(async ({ connection, name, sql }) => {
      calls.push(`create ${name}: ${sql}`);
      const at = stamp();
      const q = {
        id: `q${next++}`, connection, name, sql, createdAt: at, updatedAt: at,
      };
      rows.set(q.id, q);
      return q;
    }),
    update: vi.fn(async (id: string, change) => {
      calls.push(`update ${id}: ${JSON.stringify(change)}`);
      const q = rows.get(id);
      if (!q) {
        throw Object.assign(new Error('query not found'), { status: 404 });
      }
      const changed = { ...q, ...change, updatedAt: stamp() };
      rows.set(id, changed);
      return changed;
    }),
    remove: vi.fn(async (id: string) => {
      calls.push(`delete ${id}`);
      rows.delete(id);
    }),
  };
  return { api, calls, rows };
}

const query = (id: string, name: string, sql: string, updatedAt: string): SavedSqlQuery => ({
  id, connection: 'pg', name, sql, createdAt: updatedAt, updatedAt,
});

describe('saved SQL runner statements', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    window.localStorage.clear();
  });

  it('names a new statement one past the highest "Query N"', () => {
    expect(nextName([])).toBe('Query 1');
    expect(nextName([query('a', 'Query 2', '', ''), query('b', 'Sales', '', ''), query('c', 'Query 7', '', '')])).toBe('Query 8');
  });

  it('creates the statement at its first save, then saves each pause in typing', async () => {
    const { api, calls } = fakeServer();
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    expect(saved.getState()).toMatchObject({ available: true, loading: false, currentId: null, sql: '' });

    saved.edit('SELECT');
    saved.edit('SELECT 1');
    expect(calls).toEqual(['list pg']);
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(calls).toEqual(['list pg', 'create Query 1: SELECT 1']);
    expect(saved.getState()).toMatchObject({ currentId: 'q1', status: 'saved' });
    expect(window.localStorage.getItem(currentKey('pg'))).toBe('q1');

    saved.edit('SELECT 2');
    expect(saved.getState().status).toBe('saved');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(calls.slice(2)).toEqual(['update q1: {"sql":"SELECT 2"}']);
    expect(saved.getState().queries.map((q) => [q.name, q.sql])).toEqual([['Query 1', 'SELECT 2']]);
  });

  it('never creates a statement twice when the user types while it is being created', async () => {
    const { api, calls } = fakeServer();
    let release!: () => void;
    const create = api.create;
    api.create = vi.fn(async (q) => {
      await new Promise<void>((resolve) => {
        release = resolve;
      });
      return create(q);
    });
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    saved.edit('SELECT 1');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    saved.edit('SELECT 12');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    release();
    await saved.flush();
    expect(calls).toEqual(['list pg', 'create Query 1: SELECT 1', 'update q1: {"sql":"SELECT 12"}']);
    expect(saved.getState()).toMatchObject({ currentId: 'q1', sql: 'SELECT 12', status: 'saved' });
  });

  it('opens the statement last open, saves before switching, and keeps nothing empty', async () => {
    const { api, calls } = fakeServer([
      query('a', 'Orders', 'SELECT * FROM orders', '2026-01-02T00:00:00Z'),
      query('b', 'Users', 'SELECT * FROM users', '2026-01-03T00:00:00Z'),
    ]);
    window.localStorage.setItem(currentKey('pg'), 'a');
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    expect(saved.getState()).toMatchObject({ currentId: 'a', sql: 'SELECT * FROM orders' });
    expect(saved.getState().queries.map((q) => q.id)).toEqual(['b', 'a']);

    saved.edit('SELECT id FROM orders');
    await saved.select('b');
    expect(calls).toContain('update a: {"sql":"SELECT id FROM orders"}');
    expect(saved.getState()).toMatchObject({ currentId: 'b', sql: 'SELECT * FROM users' });

    await saved.newQuery();
    saved.edit('   ');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(calls.filter((c) => c.startsWith('create'))).toEqual([]);
  });

  it('renames and deletes, opening the next statement when the open one goes', async () => {
    const { api } = fakeServer([
      query('a', 'Orders', 'SELECT 1', '2026-01-02T00:00:00Z'),
      query('b', 'Users', 'SELECT 2', '2026-01-03T00:00:00Z'),
    ]);
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    expect(saved.getState().currentId).toBe('b');
    await saved.rename('a', '  Big orders ');
    expect(saved.getState().queries.find((q) => q.id === 'a')?.name).toBe('Big orders');
    await saved.remove('b');
    expect(saved.getState()).toMatchObject({ currentId: 'a', sql: 'SELECT 1' });
    expect(saved.getState().queries.map((q) => q.id)).toEqual(['a']);
  });

  it('saves again as a new statement one deleted elsewhere', async () => {
    const { api, calls, rows } = fakeServer([query('a', 'Orders', 'SELECT 1', '2026-01-02T00:00:00Z')]);
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    rows.delete('a');
    saved.edit('SELECT 3');
    await saved.flush();
    expect(calls.slice(-2)).toEqual(['update a: {"sql":"SELECT 3"}', 'create Query 1: SELECT 3']);
    expect(saved.getState()).toMatchObject({ currentId: 'q1', status: 'saved' });
  });

  it('turns the draft kept in this browser into the first saved statement', async () => {
    window.localStorage.setItem(draftKey('pg'), 'SELECT old');
    const { api, calls } = fakeServer();
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    expect(calls).toEqual(['list pg', 'create Query 1: SELECT old']);
    expect(saved.getState()).toMatchObject({ currentId: 'q1', sql: 'SELECT old' });
    expect(window.localStorage.getItem(draftKey('pg'))).toBeNull();
  });

  it('keeps the draft in this browser when the server saves no statements', async () => {
    window.localStorage.setItem(draftKey('pg'), 'SELECT kept');
    const { api } = fakeServer();
    api.list = vi.fn().mockRejectedValue(Object.assign(new Error('RBAC is not enabled'), { status: 404 }));
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    expect(saved.getState()).toMatchObject({ available: false, sql: 'SELECT kept', error: null });
    saved.edit('SELECT new');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(api.create).not.toHaveBeenCalled();
    expect(window.localStorage.getItem(draftKey('pg'))).toBe('SELECT new');
  });

  it('shows a failed save and tries again at the next edit', async () => {
    const { api } = fakeServer([query('a', 'Orders', 'SELECT 1', '2026-01-02T00:00:00Z')]);
    const update = api.update;
    api.update = vi.fn().mockRejectedValueOnce(Object.assign(new Error('unavailable'), { status: 503 }));
    const saved = new SavedQueries(api, 'pg', window.localStorage);
    await saved.load();
    saved.edit('SELECT 2');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(saved.getState()).toMatchObject({ status: 'error', error: 'Not saved: unavailable' });
    api.update = update;
    saved.edit('SELECT 22');
    await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
    expect(saved.getState()).toMatchObject({ status: 'saved', error: null });
  });
});

describe('SQL runner client: connections and saved statements', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('lists the connections the user may run on', async () => {
    const body = { connections: [{ name: 'pg', type: 'postgres' }], restricted: true };
    const fetch = vi.fn().mockResolvedValue({ ok: true, status: 200, json: async () => body });
    vi.stubGlobal('fetch', fetch);
    await expect(fetchSqlConnections('/cube/')).resolves.toEqual(body);
    expect(fetch.mock.calls[0][0]).toBe('/cube/v1/sql-connections');
  });

  it('creates with POST and saves with a PATCH that survives the page closing', async () => {
    const fetch = vi.fn().mockResolvedValue({ ok: true, status: 200, json: async () => ({}) });
    vi.stubGlobal('fetch', fetch);
    await createSqlQuery('', { connection: 'pg', name: 'Query 1', sql: 'SELECT 1' });
    await updateSqlQuery('', 'q 1', { sql: 'SELECT 2' });
    await updateSqlQuery('', 'q1', { sql: 'x'.repeat(70 * 1024) });
    expect(fetch.mock.calls.map(([url, init]) => [url, init.method, init.keepalive])).toEqual([
      ['/v1/sql-queries', 'POST', undefined],
      ['/v1/sql-queries/q%201', 'PATCH', true],
      // too large for keepalive
      ['/v1/sql-queries/q1', 'PATCH', false],
    ]);
  });
});
