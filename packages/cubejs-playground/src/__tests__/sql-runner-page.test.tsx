// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot, Root } from 'react-dom/client';
import { MemoryRouter, Route } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { SqlRunnerPage } from '../pages/Explorer/SqlRunnerPage';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const json = (status: number, body: unknown) => Promise.resolve(new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }));

describe('the SQL runner page', () => {
  let host: HTMLDivElement;
  let root: Root;
  let fetchMock: ReturnType<typeof vi.fn>;
  let statement = '';
  let canWrite = true;
  let answer: (body: any) => Promise<Response>;

  const posts = () => fetchMock.mock.calls
    .filter(([url, init]) => String(url).endsWith('/sql') && init?.method === 'POST')
    .map(([, init]) => JSON.parse(init.body));

  beforeEach(() => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    try {
      window.localStorage.clear();
    } catch {
      // no storage
    }
    answer = () => json(200, {
      connection: 'warehouse', columns: ['id', 'name'], rows: [[1, 'a'], [2, 'b'], [3, null]], tables: ['orders'], restricted: false, truncated: false, limit: 1000, elapsedMs: 4,
    });
    fetchMock = vi.fn((url: string, init: any = {}) => {
      const u = String(url);
      if (u.endsWith('/v1/sql-connections')) return json(200, { connections: [{ name: 'warehouse', type: 'postgres' }], restricted: false });
      if (u.endsWith('/sql-tables')) return json(200, { connection: 'warehouse', dialect: 'postgres', restricted: false, canWrite, tables: [] });
      if (u.includes('/v1/sql-queries?')) {
        return json(200, { queries: [{ id: 'q1', connection: 'warehouse', name: 'Query 1', sql: statement, createdAt: '2026-01-01', updatedAt: '2026-01-01' }] });
      }
      if (u.includes('/v1/sql-queries')) return json(200, { id: 'q1', connection: 'warehouse', name: 'Query 1', sql: statement, createdAt: '2026-01-01', updatedAt: '2026-01-01' });
      if (u.endsWith('/sql') && init.method === 'POST') return answer(JSON.parse(init.body));
      return json(404, { error: 'not here' });
    });
    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  async function open(sql: string) {
    statement = sql;
    await act(async () => {
      root.render(createElement(
        MemoryRouter,
        { initialEntries: ['/explorer/playground/sql/warehouse'] },
        createElement(Route, { path: '/explorer/playground/sql/:connection', component: SqlRunnerPage }),
      ));
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
  }
  const q = (selector: string) => document.querySelector(selector) as HTMLElement | null;
  const click = async (el: HTMLElement | null) => {
    await act(async () => { el!.click(); });
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
  };

  it('numbers the rows it returns', async () => {
    await open('SELECT id, name FROM orders');
    await click(q('[data-testid="sql-run"]'));
    const head = [...host.querySelectorAll('[data-testid="sql-result"] thead th')].map((th) => th.textContent);
    expect(head).toEqual(['#', 'id', 'name']);
    const numbers = [...host.querySelectorAll('[data-testid="sql-row-number"]')].map((td) => td.textContent);
    expect(numbers).toEqual(['1', '2', '3']);
  });

  it('asks before a statement that removes or changes data, and runs it once confirmed', async () => {
    answer = (body) => (body.confirm
      ? json(200, {
        connection: 'warehouse', columns: [], rows: [], tables: [], restricted: false, truncated: false, limit: 1000, elapsedMs: 2, write: true, statement: 'DROP TABLE',
      })
      : json(409, { error: 'DROP TABLE removes or changes data: confirm to run it', problems: { confirm: true, statement: 'DROP TABLE' } }));
    await open('DROP TABLE orders');
    await click(q('[data-testid="sql-run"]'));
    // Nothing ran yet: the dialog shows the statement.
    const dialog = q('[data-testid="sql-confirm"]');
    expect(dialog?.textContent).toContain('DROP TABLE');
    expect(dialog?.textContent).toContain('DROP TABLE orders');
    expect(q('[data-testid="sql-error"]')).toBeNull();
    expect(posts()).toEqual([{ sql: 'DROP TABLE orders' }]);

    await click(q('[data-testid="sql-confirm-run"]'));
    expect(posts()[1]).toEqual({ sql: 'DROP TABLE orders', confirm: true });
    expect(host.textContent).toContain('DROP TABLE ran');
    // The tables are read again: one may be gone.
    expect(fetchMock.mock.calls.filter(([url]) => String(url).endsWith('/sql-tables')).length).toBe(2);
  });

  it('runs nothing when the confirmation is cancelled', async () => {
    answer = () => json(409, { error: 'DELETE removes or changes data: confirm to run it', problems: { confirm: true, statement: 'DELETE' } });
    await open('DELETE FROM orders');
    await click(q('[data-testid="sql-run"]'));
    await click(q('[data-testid="sql-confirm-cancel"]'));
    expect(posts()).toHaveLength(1);
    expect(q('[data-testid="sql-confirm"]')).toBeNull();
  });

  it('tells what the user may run', async () => {
    await open('SELECT 1');
    expect(host.textContent).toContain('SELECT reads with your access rules');
    expect(host.textContent).toContain('INSERT, UPDATE, DELETE, CREATE, DROP, ALTER');
    act(() => root.unmount());
    root = createRoot(host);
    canWrite = false;
    await open('SELECT 1');
    expect(host.textContent).toContain('Read-only: one SELECT, up to 1,000 rows.');
  });
});
