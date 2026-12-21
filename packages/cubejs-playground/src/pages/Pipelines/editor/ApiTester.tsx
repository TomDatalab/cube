// The API window's tester: real calls of a pipeline's endpoints (run, the
// status of a run, cancel, the pipeline, its XML), made with the user's
// session as a client would make them, the answer shown as it came, and a
// run followed until it ends.

import { useEffect, useMemo, useRef, useState } from 'react';
import { Copy, Play, Square } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { notify, SimpleSelect, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import {
  isActive, POLL_MS, tryApi, type TriedCall,
} from '../api';
import { StatusBadge } from '../status';
import type { PipelineDefinition } from '../types';

export type Endpoint = 'run' | 'status' | 'cancel' | 'pipeline' | 'export';

export const ENDPOINTS: { value: Endpoint; label: string; method: 'GET' | 'POST' }[] = [
  { value: 'run', label: 'POST  /v1/pipelines/{id}/runs: run the pipeline', method: 'POST' },
  { value: 'status', label: 'GET  /v1/pipeline-runs/{runId}: the status of a run', method: 'GET' },
  { value: 'cancel', label: 'POST  /v1/pipeline-runs/{runId}/cancel: cancel a run', method: 'POST' },
  { value: 'pipeline', label: 'GET  /v1/pipelines/{id}: the pipeline', method: 'GET' },
  { value: 'export', label: 'GET  /v1/pipelines/{id}/export?format=xml: its XML', method: 'GET' },
];

/** The path of `endpoint`, or null while it needs a run id. */
export function endpointPath(endpoint: Endpoint, pipelineId: string, runId: string): string | null {
  const p = encodeURIComponent(pipelineId);
  const r = encodeURIComponent(runId.trim());
  switch (endpoint) {
    case 'run': return `/v1/pipelines/${p}/runs`;
    case 'status': return runId.trim() ? `/v1/pipeline-runs/${r}` : null;
    case 'cancel': return runId.trim() ? `/v1/pipeline-runs/${r}/cancel` : null;
    case 'pipeline': return `/v1/pipelines/${p}`;
    default: return `/v1/pipelines/${p}/export?format=xml`;
  }
}

/** The body a run starts with: the parameters at their defaults. */
export function defaultRunBody(definition: PipelineDefinition, wait = false): string {
  const params = Object.fromEntries(definition.parameters.map((x) => [x.name, x.default]));
  return JSON.stringify({ wait, ...(definition.parameters.length ? { params } : {}) }, null, 2);
}

/** The curl command of a call that was made (the token left as a variable). */
export function curlOf(call: Pick<TriedCall, 'method' | 'url' | 'requestBody'>): string {
  const lines = [`curl -X ${call.method} "${call.url}"`, '  -H "Authorization: Bearer $CUBE_TOKEN"', '  -H "x-cube-workspace: $CUBE_WORKSPACE"'];
  if (call.requestBody) {
    lines.push('  -H "Content-Type: application/json"', `  -d '${call.requestBody.replace(/\s*\n\s*/g, ' ')}'`);
  }
  return lines.join(' \\\n');
}

function statusTone(status: number) {
  if (status >= 200 && status < 300) {
    return 'tw:bg-emerald-500/15 tw:text-emerald-600 tw:dark:text-emerald-400';
  }
  if (status >= 400 || status === 0) {
    return 'tw:bg-destructive/15 tw:text-destructive';
  }
  return 'tw:bg-amber-500/15 tw:text-amber-600';
}

export function ApiTester({
  basePath, pipelineId, definition,
}: { basePath: string; pipelineId: string; definition: PipelineDefinition }) {
  const [endpoint, setEndpoint] = useState<Endpoint>('run');
  const [body, setBody] = useState(() => defaultRunBody(definition));
  const [runId, setRunId] = useState('');
  const [follow, setFollow] = useState(true);
  const [sending, setSending] = useState(false);
  const [answer, setAnswer] = useState<TriedCall | null>(null);
  const [polls, setPolls] = useState(0);
  const timer = useRef<ReturnType<typeof setTimeout>>();
  const live = useRef(true);
  useEffect(() => () => {
    live.current = false;
    clearTimeout(timer.current);
  }, []);

  const method = ENDPOINTS.find((e) => e.value === endpoint)!.method;
  const path = endpointPath(endpoint, pipelineId, runId);
  let bodyError: string | null = null;
  let parsed: unknown;
  if (endpoint === 'run') {
    try {
      parsed = body.trim() ? JSON.parse(body) : {};
    } catch (e) {
      bodyError = `The body is not JSON: ${(e as Error).message}`;
    }
  }
  const runStatus = answer?.json?.run?.status ?? answer?.json?.status;

  // Following a run: its status every second until it ends.
  const followRun = (id: string) => {
    clearTimeout(timer.current);
    const step = async () => {
      const next = await tryApi(basePath, 'GET', `/v1/pipeline-runs/${encodeURIComponent(id)}`);
      if (!live.current) {
        return;
      }
      setAnswer(next);
      setPolls((n) => n + 1);
      if (next.status === 200 && isActive(next.json?.status)) {
        timer.current = setTimeout(step, POLL_MS);
      }
    };
    timer.current = setTimeout(step, POLL_MS);
  };

  const send = async () => {
    if (!path || bodyError) {
      return;
    }
    clearTimeout(timer.current);
    setSending(true);
    setPolls(0);
    const result = await tryApi(basePath, method, path, endpoint === 'run' ? parsed : undefined);
    if (!live.current) {
      return;
    }
    setSending(false);
    setAnswer(result);
    const started = result.json?.runId as string | undefined;
    if (started) {
      setRunId(started);
    }
    const id = started ?? (endpoint === 'status' ? runId.trim() : undefined);
    if (follow && id && result.status < 300 && isActive(result.json?.run?.status ?? result.json?.status)) {
      followRun(id);
    }
  };

  const stopFollowing = () => clearTimeout(timer.current);

  return (
    <div className="tw:grid tw:min-h-0 tw:gap-4 tw:lg:grid-cols-2" data-testid="pipeline-api-tester">
      <div className="tw:flex tw:min-w-0 tw:flex-col tw:gap-3">
        <div className="tw:flex tw:flex-col tw:gap-1.5">
          <Label htmlFor="api-endpoint">Endpoint</Label>
          <SimpleSelect
            id="api-endpoint"
            value={endpoint}
            options={ENDPOINTS.map((e) => ({ value: e.value, label: e.label }))}
            onChange={(v) => v && setEndpoint(v as Endpoint)}
          />
        </div>
        {endpoint === 'status' || endpoint === 'cancel' ? (
          <div className="tw:flex tw:flex-col tw:gap-1.5">
            <Label htmlFor="api-run-id">Run id</Label>
            <Input id="api-run-id" value={runId} onChange={(e) => setRunId(e.target.value)} placeholder="Run the pipeline first, or paste a run id" className="tw:font-mono tw:text-xs" />
          </div>
        ) : null}
        {endpoint === 'run' ? (
          <div className="tw:flex tw:flex-col tw:gap-1.5">
            <div className="tw:flex tw:items-center tw:justify-between">
              <Label htmlFor="api-body">Body</Label>
              <div className="tw:flex tw:gap-1">
                <Button size="xs" variant="ghost" onClick={() => setBody(defaultRunBody(definition, false))}>Start and return</Button>
                <Button size="xs" variant="ghost" onClick={() => setBody(defaultRunBody(definition, true))}>Wait for the end</Button>
              </div>
            </div>
            <Textarea
              id="api-body"
              value={body}
              spellCheck={false}
              onChange={(e) => setBody(e.target.value)}
              className="tw:min-h-36 tw:font-mono tw:text-xs"
              aria-invalid={bodyError ? true : undefined}
            />
            {bodyError ? <p className="tw:m-0 tw:text-xs tw:text-destructive">{bodyError}</p> : (
              <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">
                <code>wait</code>: answer when the run ends (up to <code>waitSeconds</code>, 300 at most); <code>params</code>: the pipeline&apos;s parameters.
              </p>
            )}
          </div>
        ) : null}
        <div className="tw:flex tw:items-center tw:gap-2">
          <Switch id="api-follow" checked={follow} onCheckedChange={setFollow} />
          <Label htmlFor="api-follow" className="tw:font-normal">Follow the run until it ends</Label>
        </div>
        <div className="tw:flex tw:items-center tw:gap-2">
          <Button onClick={send} disabled={sending || !path || !!bodyError}>
            {sending ? <Spinner className="tw:text-current" /> : <Play />}
            Send request
          </Button>
          {answer && isActive(runStatus) && polls > 0 ? (
            <Button variant="outline" onClick={stopFollowing}>
              <Square />
              Stop following
            </Button>
          ) : null}
        </div>
        <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">
          A real call with your session and workspace: a run started here is listed with the trigger API.
        </p>
      </div>

      <div className="tw:flex tw:min-w-0 tw:flex-col tw:gap-2" aria-live="polite">
        <Label>Response</Label>
        {answer ? (
          <>
            <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2 tw:text-xs">
              <span className={cn('tw:rounded tw:px-2 tw:py-0.5 tw:font-mono tw:font-semibold', statusTone(answer.status))} data-testid="api-answer-status">
                {answer.status || 'ERR'} {answer.statusText}
              </span>
              <span className="tw:text-muted-foreground">{answer.ms} ms</span>
              {runStatus ? <StatusBadge status={runStatus} /> : null}
              {polls ? <span className="tw:text-muted-foreground">{polls} status check{polls > 1 ? 's' : ''}</span> : null}
              <span className="tw:ml-auto tw:truncate tw:font-mono tw:text-muted-foreground" title={answer.url}>{answer.method} {answer.url.replace(/^https?:\/\/[^/]+/, '')}</span>
            </div>
            <pre className="tw:m-0 tw:max-h-[46vh] tw:min-h-36 tw:overflow-auto tw:rounded-md tw:bg-muted tw:p-3 tw:font-mono tw:text-xs tw:whitespace-pre" data-testid="api-answer-body">{answer.body || '(empty)'}</pre>
            <details className="tw:text-xs">
              <summary className="tw:cursor-pointer tw:text-muted-foreground">The same call with curl</summary>
              <div className="tw:relative tw:mt-2">
                <pre className="tw:m-0 tw:overflow-x-auto tw:rounded-md tw:bg-muted tw:p-3 tw:pr-10 tw:font-mono tw:text-xs">{curlOf(answer)}</pre>
                <Button
                  size="icon-xs"
                  variant="ghost"
                  className="tw:absolute tw:top-2 tw:right-2"
                  aria-label="Copy the curl command"
                  onClick={() => {
                    void navigator.clipboard?.writeText(curlOf(answer));
                    notify.success('Copied');
                  }}
                >
                  <Copy />
                </Button>
              </div>
            </details>
          </>
        ) : (
          <div className="tw:flex tw:min-h-36 tw:items-center tw:justify-center tw:rounded-md tw:border tw:border-dashed tw:text-sm tw:text-muted-foreground">
            Send a request to see the answer here.
          </div>
        )}
      </div>
    </div>
  );
}
