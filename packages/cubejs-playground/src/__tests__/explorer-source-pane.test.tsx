// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  workspaceHeaders: () => ({ 'X-Cube-Workspace': 'session-ws' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));

// eslint-disable-next-line import/first
import { newChart } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import { DataPane } from '../pages/Explorer/Panes';
// eslint-disable-next-line import/first
import { SourceDialog } from '../pages/Explorer/SourceDialog';
// eslint-disable-next-line import/first
import { Source, sourceCube } from '../pages/Explorer/sources';

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

const TABLES = {
  connection: 'bossa_sfdb',
  dialect: 'click_house',
  restricted: true,
  tables: [
    { table: 'public.wells', cubes: ['Wells'], columns: ['bacia', 'valor', 'dt'], modeled: true },
    { table: 'public.secret', cubes: ['Secret'], columns: [], unavailable: 'Your role may not read Secret', modeled: true },
  ],
};

const wells: Source = {
  id: 'a',
  name: 'public.wells',
  connection: 'bossa_sfdb',
  table: 'public.wells',
  columns: [{ name: 'bacia', kind: 'text' }, { name: 'valor', kind: 'number' }, { name: 'dt', kind: 'time' }],
};

describe('connection sources in the dashboard', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let fetchMock: ReturnType<typeof vi.fn>;
  let sqlAnswer: any;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    sqlAnswer = { columns: ['bacia', 'valor', 'dt'], rows: [['Campos', '12.5', '2024-07-16 00:00:00'], ['Santos', '3', null]] };
    fetchMock = vi.fn((url: string) => {
      if (url === '/cube/v1/sql-connections') return answer(200, { connections: [{ name: 'bossa_sfdb', type: 'clickhouse' }, { name: 'bossa_azure', type: 'azurestorage' }], restricted: true });
      if (url === '/cube/v1/connections/bossa_sfdb/sql-tables') return answer(200, TABLES);
      if (url === '/cube/v1/connections/bossa_sfdb/sql') return answer(200, sqlAnswer);
      return answer(404, { error: `unexpected ${url}` });
    });
    vi.stubGlobal('fetch', fetchMock);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  const q = (sel: string) => document.body.querySelector(sel) as HTMLElement | null;
  const click = (sel: string) => act(async () => { q(sel)!.click(); });
  const type = async (sel: string, value: string) => {
    const el = q(sel) as HTMLInputElement | HTMLTextAreaElement;
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    await act(async () => {
      Object.getOwnPropertyDescriptor(proto, 'value')!.set!.call(el, value);
      el.dispatchEvent(new Event('input', { bubbles: true }));
    });
  };
  const choose = async (sel: string, value: string) => {
    const el = q(sel) as HTMLSelectElement;
    await act(async () => {
      el.value = value;
      el.dispatchEvent(new Event('change', { bubbles: true }));
    });
  };

  async function openDialog(onSave = vi.fn()) {
    await act(async () => {
      root.render(createElement(SourceDialog, { basePath: '/cube', workspaceId: 'ws-1', onSave, onClose: vi.fn() }));
    });
    await settle();
    return onSave;
  }

  it('adds a table of a connection, its columns kinds from sample rows', async () => {
    const onSave = await openDialog();
    expect(q('[data-testid="source-connection-bossa_sfdb"]')).not.toBeNull();
    expect(q('[data-testid="source-connection-bossa_azure"]')).not.toBeNull();
    // The dashboard's workspace, not the session's.
    expect(fetchMock.mock.calls[0][1].headers['X-Cube-Workspace']).toBe('ws-1');
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    expect((q('[data-testid="source-table-public.secret"]') as HTMLButtonElement).disabled).toBe(true);
    expect(q('[data-testid="source-table-public.secret"]')!.getAttribute('title')).toBe('Your role may not read Secret');
    await click('[data-testid="source-table-public.wells"]');
    expect((q('[data-testid="source-name"]') as HTMLInputElement).value).toBe('public.wells');
    await click('[data-testid="source-save"]');
    await settle();
    const sample = fetchMock.mock.calls.find(([u]) => u === '/cube/v1/connections/bossa_sfdb/sql')!;
    expect(JSON.parse(sample[1].body)).toEqual({ sql: 'SELECT bacia, valor, dt FROM public.wells', limit: 200 });
    expect(onSave).toHaveBeenCalledTimes(1);
    const saved: Source = onSave.mock.calls[0][0];
    expect(saved).toMatchObject({ name: 'public.wells', connection: 'bossa_sfdb', table: 'public.wells' });
    expect(saved.columns).toEqual([{ name: 'bacia', kind: 'text' }, { name: 'valor', kind: 'number' }, { name: 'dt', kind: 'time' }]);
    expect(saved.sql).toBeUndefined();
  });

  it('a table whose model quotes its names keeps them plain', async () => {
    TABLES.tables.push({ table: '`dfos`.`das_events`', cubes: ['Events'], columns: ['`event_id`', '`detected_at`'], modeled: true });
    sqlAnswer = { columns: ['event_id', 'detected_at'], rows: [['7', '2024-04-07 03:00:13']] };
    const onSave = await openDialog();
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    await click('[data-testid="source-table-`dfos`.`das_events`"]');
    await click('[data-testid="source-save"]');
    await settle();
    TABLES.tables.pop();
    const sample = fetchMock.mock.calls.find(([u]) => u === '/cube/v1/connections/bossa_sfdb/sql')!;
    expect(JSON.parse(sample[1].body).sql).toBe('SELECT event_id, detected_at FROM `dfos`.`das_events`');
    const saved: Source = onSave.mock.calls[0][0];
    expect(saved.name).toBe('dfos.das_events');
    expect(saved.columns).toEqual([{ name: 'event_id', kind: 'number' }, { name: 'detected_at', kind: 'time' }]);
  });

  it('matches sample columns whatever their case', async () => {
    sqlAnswer = { columns: ['BACIA', 'VALOR', 'DT'], rows: [['Campos', '12.5', '2024-07-16 00:00:00']] };
    const onSave = await openDialog();
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    await click('[data-testid="source-table-public.wells"]');
    await click('[data-testid="source-save"]');
    await settle();
    expect(onSave.mock.calls[0][0].columns).toEqual([{ name: 'bacia', kind: 'text' }, { name: 'valor', kind: 'number' }, { name: 'dt', kind: 'time' }]);
  });

  it('a restricted user cannot start a source with WITH', async () => {
    const onSave = await openDialog();
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    await click('[data-testid="source-mode-sql"]');
    await type('[data-testid="source-sql"]', 'WITH x AS (SELECT 1 AS n) SELECT n FROM x');
    sqlAnswer = { columns: ['n'], rows: [['1']] };
    await click('[data-testid="source-save"]');
    await settle();
    expect(q('[data-testid="source-error"]')!.textContent).toBe('Write the statement without WITH: a dashboard reads it as a subquery, where your access rules allow none. Use a subquery in FROM instead.');
    expect(onSave).not.toHaveBeenCalled();
  });

  it('adds a SQL statement, with a preview', async () => {
    const onSave = await openDialog();
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    await click('[data-testid="source-mode-sql"]');
    await type('[data-testid="source-sql"]', 'SELECT bacia, sum(valor) AS total FROM public.wells GROUP BY bacia');
    sqlAnswer = { columns: ['bacia', 'total'], rows: [['Campos', '40']] };
    await click('[data-testid="source-preview"]');
    await settle();
    expect(q('[data-testid="source-preview-rows"]')!.textContent).toContain('Campos');
    await click('[data-testid="source-save"]');
    await settle();
    const saved: Source = onSave.mock.calls[0][0];
    expect(saved.sql).toBe('SELECT bacia, sum(valor) AS total FROM public.wells GROUP BY bacia');
    expect(saved.table).toBeUndefined();
    expect(saved.name).toBe('SQL 1');
    expect(saved.columns).toEqual([{ name: 'bacia', kind: 'text' }, { name: 'total', kind: 'number' }]);
  });

  it('a statement with no rows cannot list its fields', async () => {
    const onSave = await openDialog();
    await click('[data-testid="source-connection-bossa_sfdb"]');
    await settle();
    await click('[data-testid="source-mode-sql"]');
    await type('[data-testid="source-sql"]', 'SELECT * FROM public.wells WHERE 1 = 0');
    sqlAnswer = { columns: [], rows: [] };
    await click('[data-testid="source-save"]');
    await settle();
    expect(q('[data-testid="source-error"]')!.textContent).toBe('The statement returned no rows: its fields come from its rows');
    expect(onSave).not.toHaveBeenCalled();
  });

  function renderPane(props: Partial<Parameters<typeof DataPane>[0]> = {}) {
    const chart = { ...newChart('bar', {}, []), cube: 'src_a' };
    const onChange = vi.fn();
    const onUpdateSource = vi.fn();
    const onRemoveSource = vi.fn();
    act(() => {
      root.render(createElement(DataPane, {
        cubes: [sourceCube(wells)],
        error: null,
        chart,
        readOnly: false,
        onChange,
        onClose: vi.fn(),
        basePath: '/cube',
        workspaceId: 'ws-1',
        sources: [wells],
        onAddSource: vi.fn(),
        onUpdateSource,
        onRemoveSource,
        sourceUses: () => 0,
        ...props,
      }));
    });
    return { chart, onChange, onUpdateSource, onRemoveSource };
  }

  it('shows a source column by column, with the aggregation to add', async () => {
    const { chart, onChange } = renderPane();
    expect(q('[data-testid="add-source"]')).not.toBeNull();
    expect(q('[data-testid="field-src_a.bacia"]')).not.toBeNull();
    expect(q('[data-testid="field-src_a.dt"]')).not.toBeNull();
    expect(q('[data-testid="field-src_a.__count"]')).not.toBeNull();
    await choose('[data-testid="agg-valor"]', 'avg');
    const box = q('[data-testid="measure-valor"] button[role="checkbox"]') as HTMLButtonElement;
    await act(async () => box.click());
    const next = onChange.mock.calls.at(-1)![0];
    expect(Object.values(next.wells).flat()).toContain('src_a.valor__avg');
    expect(chart.cube).toBe('src_a');
  });

  it('changes a column kind', async () => {
    const { onUpdateSource } = renderPane();
    await choose('[data-testid="kind-bacia"]', 'time');
    expect(onUpdateSource).toHaveBeenCalledWith({
      ...wells, columns: [{ name: 'bacia', kind: 'time' }, wells.columns[1], wells.columns[2]],
    });
  });

  it('removes a source', async () => {
    const { onRemoveSource } = renderPane();
    await click('[data-testid="remove-source"]');
    expect(onRemoveSource).toHaveBeenCalledWith('a');
  });

  it('read-only shows no editing', () => {
    renderPane({ readOnly: true });
    expect(q('[data-testid="add-source"]')).toBeNull();
    expect(q('[data-testid="remove-source"]')).toBeNull();
    expect(q('[data-testid="kind-bacia"]')).toBeNull();
  });
});
