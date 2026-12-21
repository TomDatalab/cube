// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot, Root } from 'react-dom/client';
import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import {
  ApiTester, curlOf, defaultRunBody, endpointPath,
} from '../pages/Pipelines/editor/ApiTester';
import { newDefinition } from '../pages/Pipelines/graph';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const def = { ...newDefinition('batch'), parameters: [{ name: 'day', default: '2024-08-04', description: '' }] } as any;

describe('the API tester helpers', () => {
  it('builds the path of each endpoint, waiting for a run id where one is needed', () => {
    expect(endpointPath('run', 'p 1', '')).toBe('/v1/pipelines/p%201/runs');
    expect(endpointPath('status', 'p1', '')).toBeNull();
    expect(endpointPath('status', 'p1', ' r1 ')).toBe('/v1/pipeline-runs/r1');
    expect(endpointPath('cancel', 'p1', 'r1')).toBe('/v1/pipeline-runs/r1/cancel');
    expect(endpointPath('export', 'p1', '')).toBe('/v1/pipelines/p1/export?format=xml');
  });

  it('starts a run with the parameters at their defaults', () => {
    expect(JSON.parse(defaultRunBody(def))).toEqual({ wait: false, params: { day: '2024-08-04' } });
    expect(JSON.parse(defaultRunBody(newDefinition('batch'), true))).toEqual({ wait: true });
  });

  it('writes the call as curl, the token left as a variable', () => {
    const curl = curlOf({ method: 'POST', url: 'http://h/cube/v1/pipelines/p1/runs', requestBody: '{\n  "wait": false\n}' });
    expect(curl).toContain('curl -X POST "http://h/cube/v1/pipelines/p1/runs"');
    expect(curl).toContain('Bearer $CUBE_TOKEN');
    expect(curl).toContain(`-d '{ "wait": false }'`);
  });
});

describe('the API tester', () => {
  let host: HTMLDivElement;
  let root: Root;
  let fetchMock: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    vi.useFakeTimers();
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
  });
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  const reply = (status: number, body: unknown) => Promise.resolve(new Response(JSON.stringify(body), {
    status, headers: { 'content-type': 'application/json' },
  }));
  const button = (name: string) => [...host.querySelectorAll('button')].find((b) => b.textContent?.includes(name)) as HTMLButtonElement;
  const flush = async () => {
    for (let i = 0; i < 5; i += 1) {
      // eslint-disable-next-line no-await-in-loop
      await act(async () => { await Promise.resolve(); });
    }
  };

  it('runs the pipeline for real, without the UI marker, then follows the run until it ends', async () => {
    fetchMock
      .mockImplementationOnce(() => reply(202, { runId: 'r1', status: 'queued', statusUrl: '/cube/v1/pipeline-runs/r1' }))
      .mockImplementationOnce(() => reply(200, { id: 'r1', status: 'running' }))
      .mockImplementationOnce(() => reply(200, { id: 'r1', status: 'succeeded', rowsWritten: 10 }));
    act(() => root.render(createElement(ApiTester, { basePath: '/cube', pipelineId: 'p1', definition: def })));
    await act(async () => button('Send request').click());
    await flush();

    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/cube/v1/pipelines/p1/runs');
    expect(init.method).toBe('POST');
    expect(JSON.parse(init.body)).toEqual({ wait: false, params: { day: '2024-08-04' } });
    expect(init.headers['X-Cube-Client']).toBeUndefined();
    expect(host.querySelector('[data-testid="api-answer-status"]')?.textContent).toContain('202');
    expect(host.querySelector('[data-testid="api-answer-body"]')?.textContent).toContain('"runId": "r1"');

    await act(async () => { vi.advanceTimersByTime(1000); });
    await flush();
    await act(async () => { vi.advanceTimersByTime(1000); });
    await flush();
    expect(fetchMock.mock.calls.slice(1).map((c) => c[0])).toEqual(['/cube/v1/pipeline-runs/r1', '/cube/v1/pipeline-runs/r1']);
    expect(host.querySelector('[data-testid="api-answer-body"]')?.textContent).toContain('"succeeded"');
    // ended: no more checks
    await act(async () => { vi.advanceTimersByTime(5000); });
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  it('shows an error answer as it came, and refuses a body that is not JSON', async () => {
    fetchMock.mockImplementationOnce(() => reply(403, { error: 'Forbidden: execute' }));
    act(() => root.render(createElement(ApiTester, { basePath: '/cube', pipelineId: 'p1', definition: def })));
    await act(async () => button('Send request').click());
    await flush();
    expect(host.querySelector('[data-testid="api-answer-status"]')?.textContent).toContain('403');
    expect(host.querySelector('[data-testid="api-answer-body"]')?.textContent).toContain('Forbidden: execute');

    const body = host.querySelector('#api-body') as HTMLTextAreaElement;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
      setter.call(body, '{ wait: ');
      body.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(host.textContent).toContain('The body is not JSON');
    expect(button('Send request').disabled).toBe(true);
  });
});
