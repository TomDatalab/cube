// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot, Root } from 'react-dom/client';
import { MemoryRouter, Route, Switch } from 'react-router-dom';
import type { PipelineDefinition } from '../pages/Pipelines/types';
import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import { PipelinesListPage } from '../pages/Pipelines/PipelinesListPage';
import { PipelineEditorPage } from '../pages/Pipelines/PipelineEditorPage';
import { MonitorPage } from '../pages/Pipelines/MonitorPage';
import { RunDetailPage } from '../pages/Pipelines/RunDetailPage';
import { NODE_TYPES } from '../pages/Pipelines/editor/PipelineNodeView';
import { addNode, newDefinition } from '../pages/Pipelines/graph';

// React Flow, as a list: each node rendered by the node types it is given.
const flow = vi.hoisted(() => ({ props: null as any }));
vi.mock('@xyflow/react', async () => {
  const React = await import('react');
  const h = React.createElement;
  return {
    ReactFlow: (props: any) => {
      flow.props = props;
      return h(
        'div',
        { 'data-testid': 'flow' },
        h('ul', null, props.nodes.map((n: any) => h('li', { key: n.id, 'data-node': n.id }, h(props.nodeTypes[n.type], { id: n.id, data: n.data, selected: n.selected })))),
        h('ul', null, props.edges.map((e: any) => h('li', { key: e.id, 'data-edge': e.id, className: e.className }))),
        props.children,
      );
    },
    ReactFlowProvider: ({ children }: any) => children,
    Handle: ({ type, id, children }: any) => h('span', { 'data-handle': type, 'data-id': id }, children),
    Position: {
      Left: 'left', Right: 'right', Top: 'top', Bottom: 'bottom',
    },
    MiniMap: () => null,
    Controls: () => null,
    Background: () => null,
    BackgroundVariant: { Dots: 'dots' },
    useReactFlow: () => ({ screenToFlowPosition: (p: any) => p, fitView: () => undefined }),
  };
});

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
(globalThis as any).ResizeObserver ??= class {
  observe() {}

  unobserve() {}

  disconnect() {}
};

const json = (status: number, body: unknown) => Promise.resolve(new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }));

const PIPELINE = {
  id: 'p1',
  name: 'Daily orders',
  description: 'Orders to Parquet',
  mode: 'batch',
  definition: newDefinition('batch'),
  version: 3,
  schedule: {
    kind: 'interval', everyMinutes: 15, enabled: true, timezone: 'UTC',
  },
  createdAt: '2026-12-01T00:00:00Z',
  updatedAt: '2026-12-20T10:00:00Z',
  lastRuns: [
    {
      id: 'r2', status: 'failed', trigger: 'schedule', startedAt: '2026-12-20T10:00:00Z', finishedAt: '2026-12-20T10:00:05Z',
    },
    {
      id: 'r1', status: 'succeeded', trigger: 'manual', startedAt: '2026-12-19T10:00:00Z', finishedAt: '2026-12-19T10:00:05Z',
    },
  ],
};

const STREAM = {
  ...PIPELINE, id: 'p2', name: 'Trades', mode: 'streaming', definition: newDefinition('streaming'), schedule: null, lastRuns: [],
};

const ranDef = (() => {
  let d = newDefinition('batch');
  d = addNode(d, 'source.generator', { x: 0, y: 0 }).definition;
  d = addNode(d, 'sink.storage', { x: 220, y: 0 }).definition;
  return { ...d, edges: [{ id: 'e1', from: 'n1', fromPort: 'out', to: 'n2', toPort: 'in' }] };
})();

const RUN = {
  id: 'r9',
  pipelineId: 'p1',
  pipelineName: 'Daily orders',
  pipelineVersion: 3,
  status: 'running',
  trigger: 'api',
  runBy: 'ana',
  params: { day: '2026-12-20' },
  queuedAt: '2026-12-20T10:00:00Z',
  startedAt: '2026-12-20T10:00:01Z',
  finishedAt: null,
  rowsRead: 1200,
  rowsWritten: 800,
  bytesWritten: 4096,
  nodes: { n1: { status: 'succeeded', rows: 1200, durationMs: 40 }, n2: { status: 'running', rows: 800 } },
  logs: [{
    at: '2026-12-20T10:00:01.123Z', level: 'info', node: 'n1', message: 'Read 1200 rows',
  }],
  outputs: [{
    node: 'n2', kind: 'storage', path: 'public/lake/orders.parquet', rows: 800, bytes: 4096,
  }],
  error: null,
  definition: ranDef,
};

describe('the pipelines pages', () => {
  let host: HTMLDivElement;
  let root: Root;
  let fetchMock: ReturnType<typeof vi.fn>;

  const calls = (method: string, path: string) => fetchMock.mock.calls
    .filter(([url, init]) => (init?.method ?? 'GET') === method && String(url).split('?')[0] === path)
    .map(([url, init]) => ({ url: String(url), body: init?.body, headers: init?.headers ?? {} }));

  beforeEach(() => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    fetchMock = vi.fn((url: string, init: any = {}) => {
      const u = String(url);
      const method = init.method ?? 'GET';
      const path = u.split('?')[0];
      if (path === '/v1/pipelines' && method === 'GET') return json(200, { pipelines: [PIPELINE, STREAM] });
      if (path === '/v1/pipelines/import') return json(201, { ...PIPELINE, id: 'p7', name: 'Imported' });
      if (path === '/v1/pipelines/p1' && method === 'GET') return json(200, PIPELINE);
      if (path === '/v1/pipelines/p1' && method === 'PUT') return json(200, { ...PIPELINE, ...JSON.parse(init.body), version: 4 });
      if (path === '/v1/pipelines/preview') {
        return json(200, {
          columns: [{ name: 'id', type: 'BIGINT' }, { name: 'value', type: 'DOUBLE' }], rows: [[1, 0.5], [2, null]], rowCount: 2, elapsedMs: 7,
        });
      }
      if (path === '/v1/pipeline-runs/stats') {
        return json(200, {
          days: 14,
          total: 12,
          byStatus: { succeeded: 9, failed: 2, running: 1 },
          successRate: 0.818,
          rowsWritten: 123456,
          avgDurationMs: 2500,
          perDay: [{ day: '2026-12-19', byStatus: { succeeded: 4, failed: 1 } }, { day: '2026-12-20', byStatus: { succeeded: 5, failed: 1, running: 1 } }],
        });
      }
      if (path === '/v1/pipeline-runs') return json(200, { runs: [RUN, { ...RUN, id: 'r8', status: 'failed', error: 'boom' }] });
      if (path === '/v1/pipeline-runs/r9') return json(200, RUN);
      if (path === '/v1/pipeline-runs/r9/cancel') return json(204, null);
      if (path === '/v1/sql-connections') return json(200, { connections: [{ name: 'warehouse', type: 'postgres' }], restricted: false });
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

  const settle = async (ms = 30) => {
    await act(async () => { await new Promise((r) => setTimeout(r, ms)); });
  };

  async function open(path: string) {
    await act(async () => {
      root.render(createElement(
        MemoryRouter,
        { initialEntries: [path] },
        createElement(
          Switch,
          null,
          createElement(Route, { exact: true, path: '/pipelines/monitor', component: MonitorPage }),
          createElement(Route, { exact: true, path: '/pipelines/runs/:runId', component: RunDetailPage }),
          createElement(Route, { exact: true, path: '/pipelines/p7', render: () => createElement('p', { 'data-testid': 'opened' }, 'opened p7') }),
          createElement(Route, { exact: true, path: '/pipelines/:id', component: PipelineEditorPage }),
          createElement(Route, { path: '/pipelines', component: PipelinesListPage }),
        ),
      ));
    });
    await settle();
  }

  const q = (selector: string) => document.querySelector(selector) as HTMLElement | null;
  const click = async (el: HTMLElement | null) => {
    expect(el).not.toBeNull();
    await act(async () => { el!.click(); });
    await settle();
  };

  it('lists the pipelines with their mode, last runs and schedule', async () => {
    await open('/pipelines');
    const list = q('[data-testid="pipelines-list"]')!;
    expect(list.textContent).toContain('Daily orders');
    expect(list.textContent).toContain('Trades');
    expect(list.textContent).toContain('streaming');
    expect(list.textContent).toContain('Every 15 min');
    expect(list.querySelectorAll('[aria-label="Last runs"] a')).toHaveLength(2);
    expect(list.textContent).toContain('No run yet');
  });

  it('imports an XML export and opens the new pipeline', async () => {
    await open('/pipelines');
    const input = q('[data-testid="pipelines-import-file"]') as HTMLInputElement;
    const xml = '<pipeline xmlns="urn:cube:pipeline:1" name="Imported" mode="batch" version="1"/>';
    const file = new File([xml], 'p.xml', { type: 'application/xml' });
    Object.defineProperty(input, 'files', { value: [file] });
    await act(async () => { input.dispatchEvent(new Event('change', { bubbles: true })); });
    await settle(50);
    const [sent] = calls('POST', '/v1/pipelines/import');
    expect(sent.body).toBe(xml);
    expect(sent.headers['Content-Type']).toBe('application/xml');
    expect(q('[data-testid="opened"]')).not.toBeNull();
  });

  it('opens the new pipeline dialog with blank starts and the templates', async () => {
    await open('/pipelines');
    await click(q('[data-testid="new-pipeline-button"]'));
    const starts = [...document.querySelectorAll('[data-start]')].map((b) => b.getAttribute('data-start'));
    expect(starts).toEqual(expect.arrayContaining(['blank-batch', 'blank-streaming', 'csv-parquet', 'dat-h5', 'websocket-table']));
  });

  it('draws the mode switch and the preview toggle with the shared controls', async () => {
    await open('/pipelines/p1');
    const modes = [...document.querySelectorAll('[aria-label="Mode"] [data-slot="tabs-trigger"]')];
    expect(modes.map((m) => m.textContent)).toEqual(['Batch', 'Streaming']);
    expect(modes[0].getAttribute('data-state')).toBe('active');
    const toggle = q('[data-testid="pipeline-preview-toggle"]')!;
    expect(toggle.getAttribute('data-slot')).toBe('button');
    expect(toggle.textContent).toContain('Data preview');
  });

  it('edits a pipeline: palette, adding a component, undo, and saving with the version it read', async () => {
    await open('/pipelines/p1');
    expect(q('[data-testid="pipeline-palette"]')).not.toBeNull();
    // batch: no streaming source offered
    expect(q('[data-component="stream.kafka"]')).toBeNull();
    expect(q('[data-component="source.storage"]')).not.toBeNull();

    await click(q('[data-component="source.generator"]'));
    expect(q('[data-testid="pipeline-node-n1"]')).not.toBeNull();
    // selected: its form and its preview
    expect(q('[data-testid="pipeline-config"]')?.textContent).toContain('Generator');
    await settle(500);
    expect(calls('POST', '/v1/pipelines/preview').length).toBeGreaterThan(0);
    expect(q('[data-testid="pipeline-preview-stats"]')?.textContent).toContain('7 ms');
    expect([...document.querySelectorAll('[data-testid="pipeline-preview-table"] thead th')].map((th) => th.textContent)).toEqual(['#', 'idBIGINT', 'valueDOUBLE']);

    // undo and redo
    await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true })); });
    expect(q('[data-testid="pipeline-node-n1"]')).toBeNull();
    await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true, shiftKey: true })); });
    expect(q('[data-testid="pipeline-node-n1"]')).not.toBeNull();

    await click(q('[data-testid="pipeline-save"]'));
    const [put] = calls('PUT', '/v1/pipelines/p1');
    const body = JSON.parse(put.body);
    expect(body.expectedVersion).toBe(3);
    expect(body.name).toBe('Daily orders');
    expect(body.definition.nodes.map((n: any) => n.type)).toEqual(['source.generator']);
    expect(q('[data-testid="pipeline-save"]')?.textContent).toBe('Saved');
  });

  it('saves with Ctrl+S', async () => {
    await open('/pipelines/p1');
    await click(q('[data-component="source.generator"]'));
    await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 's', ctrlKey: true })); });
    await settle();
    expect(calls('PUT', '/v1/pipelines/p1')).toHaveLength(1);
  });

  it('shows the API of the pipeline with its id', async () => {
    await open('/pipelines/p1');
    const api = [...document.querySelectorAll('button')].find((b) => b.textContent === 'API') as HTMLElement;
    await click(api);
    // the tester first, then the curl commands
    expect(q('[data-testid="pipeline-api-tester"]')).toBeTruthy();
    const curlTab = [...document.querySelectorAll('[role="tab"]')].find((t) => t.textContent === 'curl') as HTMLElement;
    await act(async () => {
      curlTab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }));
    });
    const text = q('[data-testid="pipeline-api"]')?.textContent ?? '';
    expect(text).toContain('/v1/pipelines/p1/runs');
    expect(text).toContain('/v1/pipeline-runs/<runId>');
    expect(text).toContain('x-cube-workspace');
  });

  it('monitors the runs: KPIs, runs per day and the runs table', async () => {
    await open('/pipelines/monitor');
    const kpis = q('[data-testid="monitor-kpis"]')?.textContent ?? '';
    expect(kpis).toContain('12');
    expect(kpis).toContain('81.8%');
    expect(kpis).toContain('123,456');
    const days = [...document.querySelectorAll('[data-testid="runs-per-day"] [role="listitem"]')].map((d) => d.getAttribute('aria-label'));
    expect(days).toEqual(['2026-12-19: 5 runs (4 succeeded, 1 failed)', '2026-12-20: 7 runs (5 succeeded, 1 failed, 1 running)']);
    const page = q('[data-testid="pipelines-monitor"]')!;
    expect(page.querySelectorAll('[data-status="running"]').length).toBeGreaterThan(0);
    expect(page.querySelectorAll('[data-status="failed"]').length).toBeGreaterThan(0);
    expect(page.textContent).toContain('refreshing');
  });

  it('shows a run: its graph with each component\'s status and rows, logs, outputs, and cancels it', async () => {
    await open('/pipelines/runs/r9');
    const detail = q('[data-testid="pipeline-run-detail"]')!;
    expect(detail.textContent).toContain('Daily orders');
    expect(q('[data-testid="pipeline-node-rows-n1"]')?.textContent).toContain('1,200');
    expect(q('[data-testid="run-metrics"]')?.textContent).toContain('800');
    expect(document.querySelector('[data-edge="e1"]')?.className).toContain('pipeline-edge-running');
    const cancel = [...document.querySelectorAll('button')].find((b) => b.textContent === 'Cancel') as HTMLElement;
    await click(cancel);
    expect(calls('POST', '/v1/pipeline-runs/r9/cancel')).toHaveLength(1);
  });
});

describe('a component on the canvas', () => {
  it('has one handle per port, named for a join and a split', async () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const View = NODE_TYPES.pipeline as any;
    const join = {
      id: 'n1', type: 'transform.join', name: 'Join', position: { x: 0, y: 0 }, config: { how: 'inner', keys: [] },
    };
    const split = {
      id: 'n2', type: 'transform.split', name: 'Split', position: { x: 0, y: 0 }, config: { branches: [{ name: 'big', condition: 'x > 1' }] },
    };
    await act(async () => {
      root.render(createElement('div', null, createElement(View, { id: 'n1', data: { node: join } }), createElement(View, { id: 'n2', data: { node: split, run: { status: 'succeeded', rows: 42 } } })));
    });
    const handles = (type: string, scope: string) => [...host.querySelectorAll(`[data-testid="${scope}"] [data-handle="${type}"]`)].map((h) => h.getAttribute('data-id'));
    // every component also has the ports of order: after (in) and done (out)
    expect(handles('target', 'pipeline-node-n1')).toEqual(['after', 'left', 'right']);
    expect(handles('source', 'pipeline-node-n1')).toEqual(['done', 'out']);
    expect(handles('source', 'pipeline-node-n2')).toEqual(['done', 'big', 'default']);
    expect(host.querySelector('[data-testid="pipeline-node-rows-n2"]')?.textContent).toContain('42');
    act(() => root.unmount());
    host.remove();
  });
});

describe('the canvas', () => {
  it('deletes a component and its links in one step, keeping the sizes React Flow measured', async () => {
    const { PipelineCanvas } = await import('../pages/Pipelines/editor/Canvas');
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const changes: any[] = [];
    let def: PipelineDefinition = ranDef;
    const render = () => root.render(createElement(PipelineCanvas, {
      definition: def,
      selected: null,
      onSelect: () => undefined,
      onChange: (next: any, transient?: boolean) => {
        changes.push({ next, transient });
        def = next;
      },
    }));
    await act(async () => { render(); });
    await act(async () => { flow.props.onNodesChange([{ type: 'dimensions', id: 'n1', dimensions: { width: 160, height: 90 } }]); });
    expect(flow.props.nodes.find((n: any) => n.id === 'n1').measured).toEqual({ width: 160, height: 90 });
    // Delete: React Flow reports the node, then its link, in the same tick
    await act(async () => {
      flow.props.onNodesChange([{ type: 'remove', id: 'n1' }]);
      flow.props.onEdgesChange([{ type: 'remove', id: 'e1' }]);
    });
    expect(changes).toHaveLength(1);
    expect(def.nodes.map((n: any) => n.id)).toEqual(['n2']);
    expect(def.edges).toEqual([]);
    act(() => root.unmount());
    host.remove();
  });
});
