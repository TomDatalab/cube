// The pipelines API (`/v1/pipelines`, `/v1/pipeline-runs`): every action of
// the editor, the list and the monitor is one of these calls.

import { authHeaders, onUnauthorized, workspaceHeaders } from '../../shared/auth';
import type {
  ComponentInfo, Pipeline, PipelineDefinition, PipelineMode, PipelineRun, PipelineSchedule, PreviewAnswer, Problem,
  RunStartAnswer, RunStats, RunStatus, RunTrigger, PipelineKind,
} from './types';
import type { CustomComponentInfo } from './catalog';

export type ApiError = Error & { status?: number; problems?: any };

const root = (basePath: string) => basePath.replace(/\/$/, '');

// The server's answer without a workspace (All workspaces), and what we say instead.
const WORKSPACE_REQUIRED = 'X-Cube-Workspace is required';
export const CHOOSE_WORKSPACE = 'Pipelines belong to a workspace: choose one in the workspace selector at the top.';

async function send(url: string, init: RequestInit & { contentType?: string } = {}): Promise<Response> {
  const { contentType, ...rest } = init;
  const response = await fetch(url, {
    ...rest,
    headers: {
      ...authHeaders(),
      ...workspaceHeaders(),
      // runs started here are "manual", by API "api"
      'X-Cube-Client': 'ui',
      ...(rest.body ? { 'Content-Type': contentType ?? 'application/json' } : {}),
    },
  });
  onUnauthorized(response);
  if (!response.ok) {
    let body: any = null;
    try {
      body = await response.json();
    } catch {
      // not JSON
    }
    const message = body?.error === WORKSPACE_REQUIRED ? CHOOSE_WORKSPACE : body?.error || `HTTP ${response.status}`;
    throw Object.assign(new Error(message), { status: response.status, problems: body?.problems }) as ApiError;
  }
  return response;
}

async function call<T>(url: string, init: RequestInit & { contentType?: string } = {}): Promise<T> {
  const response = await send(url, init);
  if (response.status === 204) {
    return undefined as T;
  }
  try {
    return (await response.json()) as T;
  } catch {
    return undefined as T;
  }
}

const json = (body: unknown) => JSON.stringify(body);
const id = (value: string) => encodeURIComponent(value);

export type PipelineInput = {
  name: string; description: string; mode: PipelineMode; definition: PipelineDefinition; kind?: PipelineKind;
};

/** The pipelines, or (`component`) the custom components, of the workspace. */
export async function listPipelines(basePath: string, kind: PipelineKind = 'pipeline'): Promise<Pipeline[]> {
  const query = kind === 'pipeline' ? '' : `?kind=${kind}`;
  const body = await call<{ pipelines: Pipeline[] }>(`${root(basePath)}/v1/pipelines${query}`);
  return body?.pipelines ?? [];
}

/** The custom components of the workspace, with their ports and parameters. */
export async function listCustomComponents(basePath: string): Promise<CustomComponentInfo[]> {
  const body = await call<{ components: CustomComponentInfo[] }>(`${root(basePath)}/v1/pipeline-components`);
  return body?.components ?? [];
}

export function createPipeline(basePath: string, input: PipelineInput): Promise<Pipeline> {
  return call(`${root(basePath)}/v1/pipelines`, { method: 'POST', body: json(input) });
}

export function getPipeline(basePath: string, pipeline: string): Promise<Pipeline> {
  return call(`${root(basePath)}/v1/pipelines/${id(pipeline)}`);
}

/** Saves a new version; 409 (`problems.version`: the live one) when someone saved in between. */
export function savePipeline(
  basePath: string,
  pipeline: string,
  input: { name: string; description: string; definition: PipelineDefinition; expectedVersion: number },
): Promise<Pipeline> {
  return call(`${root(basePath)}/v1/pipelines/${id(pipeline)}`, { method: 'PUT', body: json(input) });
}

export async function deletePipeline(basePath: string, pipeline: string): Promise<void> {
  await call(`${root(basePath)}/v1/pipelines/${id(pipeline)}`, { method: 'DELETE' });
}

export function duplicatePipeline(basePath: string, pipeline: string): Promise<Pipeline> {
  return call(`${root(basePath)}/v1/pipelines/${id(pipeline)}/duplicate`, { method: 'POST' });
}

export async function exportPipeline(basePath: string, pipeline: string, format: 'xml' | 'json' = 'xml'): Promise<string> {
  const response = await send(`${root(basePath)}/v1/pipelines/${id(pipeline)}/export?format=${format}`);
  return response.text();
}

/** Creates a pipeline from an export: XML (`<pipeline …>`) or JSON. */
export function importPipeline(basePath: string, text: string): Promise<Pipeline> {
  const xml = text.trimStart().startsWith('<');
  return call(`${root(basePath)}/v1/pipelines/import`, {
    method: 'POST', body: text, contentType: xml ? 'application/xml' : 'application/json',
  });
}

export async function fetchComponents(basePath: string): Promise<ComponentInfo[]> {
  const body = await call<{ components: ComponentInfo[] }>(`${root(basePath)}/v1/pipelines/components`);
  return body?.components ?? [];
}

export async function validatePipeline(basePath: string, definition: PipelineDefinition, kind: PipelineKind = 'pipeline'): Promise<Problem[]> {
  const body = await call<{ problems: Problem[] }>(`${root(basePath)}/v1/pipelines/validate`, { method: 'POST', body: json({ definition, kind }) });
  return body?.problems ?? [];
}

/** The rows `node` puts out, running only what feeds it. */
export function previewPipeline(
  basePath: string,
  definition: PipelineDefinition,
  node: string,
  limit = 100,
  params?: Record<string, string>,
  // the saved pipeline it edits (its secrets fill the masked ones), and its kind
  of?: { pipeline?: string; kind?: PipelineKind },
): Promise<PreviewAnswer> {
  return call(`${root(basePath)}/v1/pipelines/preview`, {
    method: 'POST', body: json({ definition, node, limit, ...(params ? { params } : {}), ...(of ?? {}) }),
  });
}

export function setSchedule(basePath: string, pipeline: string, schedule: PipelineSchedule): Promise<Pipeline> {
  return call(`${root(basePath)}/v1/pipelines/${id(pipeline)}/schedule`, { method: 'PUT', body: json(schedule) });
}

export async function deleteSchedule(basePath: string, pipeline: string): Promise<void> {
  await call(`${root(basePath)}/v1/pipelines/${id(pipeline)}/schedule`, { method: 'DELETE' });
}

/** The published endpoint: starts a run of the saved pipeline (202). */
export function startRun(
  basePath: string,
  pipeline: string,
  request: { params?: Record<string, string>; wait?: boolean } = {},
): Promise<RunStartAnswer> {
  return call(`${root(basePath)}/v1/pipelines/${id(pipeline)}/runs`, { method: 'POST', body: json(request) });
}

export async function listPipelineRuns(basePath: string, pipeline: string, limit = 50): Promise<PipelineRun[]> {
  const body = await call<{ runs: PipelineRun[] }>(`${root(basePath)}/v1/pipelines/${id(pipeline)}/runs?limit=${limit}`);
  return body?.runs ?? [];
}

export type RunFilters = { status?: RunStatus; pipeline?: string; trigger?: RunTrigger; limit?: number; before?: string };

export async function listRuns(basePath: string, filters: RunFilters = {}): Promise<PipelineRun[]> {
  const query = new URLSearchParams();
  (['status', 'pipeline', 'trigger', 'limit', 'before'] as const).forEach((k) => {
    const v = filters[k];
    if (v != null && v !== '') {
      query.set(k, String(v));
    }
  });
  const q = query.toString();
  const body = await call<{ runs: PipelineRun[] }>(`${root(basePath)}/v1/pipeline-runs${q ? `?${q}` : ''}`);
  return body?.runs ?? [];
}

export function runStats(basePath: string, days = 14): Promise<RunStats> {
  return call(`${root(basePath)}/v1/pipeline-runs/stats?days=${days}`);
}

export function getRun(basePath: string, run: string): Promise<PipelineRun> {
  return call(`${root(basePath)}/v1/pipeline-runs/${id(run)}`);
}

export async function cancelRun(basePath: string, run: string): Promise<void> {
  await call(`${root(basePath)}/v1/pipeline-runs/${id(run)}/cancel`, { method: 'POST' });
}

export const isActive = (status: RunStatus | undefined | null) => status === 'queued' || status === 'running';

/** What a call of the API tester answered: never thrown, shown as it came. */
export type TriedCall = {
  method: string;
  url: string;
  requestBody?: string;
  status: number;
  statusText: string;
  ms: number;
  contentType: string;
  // pretty JSON, or the text as it came
  body: string;
  json: any;
};

/**
 * A real call of the pipelines API, as a client would make it: the user's
 * session, the workspace, and no `X-Cube-Client` (a run it starts is an
 * "api" run). Errors come back as the answer, never thrown.
 */
export async function tryApi(basePath: string, method: 'GET' | 'POST', path: string, body?: unknown): Promise<TriedCall> {
  const url = `${root(basePath)}${path}`;
  const requestBody = body === undefined ? undefined : JSON.stringify(body, null, 2);
  const started = performance.now();
  try {
    const response = await fetch(url, {
      method,
      headers: {
        ...authHeaders(),
        ...workspaceHeaders(),
        ...(requestBody ? { 'Content-Type': 'application/json' } : {}),
      },
      body: requestBody,
    });
    onUnauthorized(response);
    const text = await response.text();
    const ms = Math.round(performance.now() - started);
    let json: any = null;
    try {
      json = text ? JSON.parse(text) : null;
    } catch {
      // not JSON (XML, text)
    }
    return {
      method,
      url: apiUrl(basePath, path),
      requestBody,
      status: response.status,
      statusText: response.statusText,
      ms,
      contentType: response.headers.get('content-type') ?? '',
      body: json !== null ? JSON.stringify(json, null, 2) : text,
      json,
    };
  } catch (e) {
    return {
      method,
      url: apiUrl(basePath, path),
      requestBody,
      status: 0,
      statusText: 'Network error',
      ms: Math.round(performance.now() - started),
      contentType: '',
      body: (e as Error).message,
      json: null,
    };
  }
}

/** The absolute URL of an API path, for the curl examples. */
export function apiUrl(basePath: string, path: string): string {
  const base = root(basePath) || '/cube';
  const origin = typeof window !== 'undefined' ? window.location.origin : '';
  return `${/^https?:/.test(base) ? '' : origin}${base}${path}`;
}

/** Saves `text` as a file the browser downloads. */
export function downloadText(text: string, fileName: string, type = 'application/xml') {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement('a');
  a.href = url;
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

/** How often an open run is asked for its status. */
export const POLL_MS = 1000;

/** The text of a picked file (FileReader where Blob.text is missing). */
export function readFileText(file: Blob): Promise<string> {
  if (typeof file.text === 'function') {
    return file.text();
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(reader.error ?? new Error('The file could not be read'));
    reader.readAsText(file);
  });
}
