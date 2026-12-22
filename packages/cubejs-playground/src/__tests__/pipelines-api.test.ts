import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import * as api from '../pages/Pipelines/api';
import { newDefinition } from '../pages/Pipelines/graph';

describe('the pipelines API client', () => {
  let fetchMock: ReturnType<typeof vi.fn>;
  let answer: { status: number; body: any; text?: string };

  beforeEach(() => {
    answer = { status: 200, body: {} };
    fetchMock = vi.fn(async () => new Response(answer.status === 204 ? null : (answer.text ?? JSON.stringify(answer.body)), {
      status: answer.status,
      headers: { 'Content-Type': answer.text ? 'application/xml' : 'application/json' },
    }));
    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  const last = () => {
    const [url, init] = fetchMock.mock.calls[fetchMock.mock.calls.length - 1];
    return { url: String(url), method: init?.method ?? 'GET', body: init?.body ? (typeof init.body === 'string' && init.body.startsWith('{') ? JSON.parse(init.body) : init.body) : undefined, headers: init?.headers ?? {} };
  };

  const def = newDefinition('batch');

  it('asks for a workspace when none is chosen, and says the calls come from the UI', async () => {
    answer = { status: 400, body: { error: 'X-Cube-Workspace is required' } };
    await expect(api.listPipelines('/cube')).rejects.toThrow(api.CHOOSE_WORKSPACE);
    expect(last().headers).toMatchObject({ 'X-Cube-Client': 'ui' });
  });

  it('lists, creates, reads, saves, duplicates and deletes pipelines', async () => {
    answer.body = { pipelines: [] };
    await api.listPipelines('/cube');
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines', method: 'GET' });

    answer.body = { id: 'p1' };
    await api.createPipeline('/cube', { name: 'Daily', description: '', mode: 'batch', definition: def });
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines', method: 'POST', body: { name: 'Daily', mode: 'batch', definition: def } });

    await api.getPipeline('/cube', 'p 1');
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines/p%201', method: 'GET' });

    await api.savePipeline('/cube', 'p1', { name: 'Daily', description: 'd', definition: def, expectedVersion: 3 });
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines/p1', method: 'PUT', body: { expectedVersion: 3, name: 'Daily' } });

    await api.duplicatePipeline('/cube', 'p1');
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines/p1/duplicate', method: 'POST' });

    answer.status = 204;
    answer.body = null;
    answer.text = '';
    await api.deletePipeline('/cube', 'p1');
    expect(last()).toMatchObject({ url: '/cube/v1/pipelines/p1', method: 'DELETE' });
  });

  it('validates, previews and lists the components', async () => {
    answer.body = { problems: [] };
    await api.validatePipeline('', def);
    expect(last()).toMatchObject({ url: '/v1/pipelines/validate', method: 'POST', body: { definition: def } });
    answer.body = { columns: [], rows: [], rowCount: 0, elapsedMs: 1 };
    await api.previewPipeline('', def, 'n2', 100);
    expect(last()).toMatchObject({ url: '/v1/pipelines/preview', method: 'POST', body: { definition: def, node: 'n2', limit: 100 } });
    answer.body = { components: [] };
    await api.fetchComponents('');
    expect(last()).toMatchObject({ url: '/v1/pipelines/components', method: 'GET' });
  });

  it('exports XML as text and imports XML with its content type', async () => {
    answer.text = '<pipeline/>';
    expect(await api.exportPipeline('', 'p1', 'xml')).toBe('<pipeline/>');
    expect(last()).toMatchObject({ url: '/v1/pipelines/p1/export?format=xml', method: 'GET' });
    answer.text = undefined;
    answer.body = { id: 'p2' };
    await api.importPipeline('', '<pipeline/>');
    const call = last();
    expect(call).toMatchObject({ url: '/v1/pipelines/import', method: 'POST', body: '<pipeline/>' });
    expect((call.headers as any)['Content-Type']).toBe('application/xml');
    await api.importPipeline('', '{"name":"x"}');
    expect((last().headers as any)['Content-Type']).toBe('application/json');
  });

  it('schedules, runs and follows runs', async () => {
    await api.setSchedule('', 'p1', { kind: 'daily', at: '02:00', enabled: true });
    expect(last()).toMatchObject({ url: '/v1/pipelines/p1/schedule', method: 'PUT', body: { kind: 'daily', at: '02:00' } });
    await api.deleteSchedule('', 'p1');
    expect(last()).toMatchObject({ url: '/v1/pipelines/p1/schedule', method: 'DELETE' });

    answer.body = { runId: 'r1', status: 'queued', statusUrl: '/v1/pipeline-runs/r1' };
    expect(await api.startRun('', 'p1', { params: { day: '2026-01-01' } })).toMatchObject({ runId: 'r1' });
    expect(last()).toMatchObject({ url: '/v1/pipelines/p1/runs', method: 'POST', body: { params: { day: '2026-01-01' } } });

    answer.body = { runs: [] };
    await api.listPipelineRuns('', 'p1', 20);
    expect(last()).toMatchObject({ url: '/v1/pipelines/p1/runs?limit=20', method: 'GET' });
    await api.listRuns('', { status: 'failed', pipeline: 'p1', trigger: 'api', limit: 50, before: 'r9' });
    expect(last().url).toBe('/v1/pipeline-runs?status=failed&pipeline=p1&trigger=api&limit=50&before=r9');
    await api.runStats('', 14);
    expect(last().url).toBe('/v1/pipeline-runs/stats?days=14');
    await api.getRun('', 'r1');
    expect(last()).toMatchObject({ url: '/v1/pipeline-runs/r1', method: 'GET' });
    await api.cancelRun('', 'r1');
    expect(last()).toMatchObject({ url: '/v1/pipeline-runs/r1/cancel', method: 'POST' });
  });

  it('surfaces the refusal with its status and problems', async () => {
    answer = { status: 409, body: { error: 'Changed by someone else', problems: { version: 4 } } };
    await expect(api.savePipeline('', 'p1', { name: 'x', description: '', definition: def, expectedVersion: 3 }))
      .rejects.toMatchObject({ message: 'Changed by someone else', status: 409, problems: { version: 4 } });
  });
});
