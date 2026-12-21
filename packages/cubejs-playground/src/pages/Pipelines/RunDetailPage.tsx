// One run: its pipeline as it ran (read only, each component coloured by how
// it went), the metrics per component, the logs, what it wrote, its error,
// and Cancel or Run again. It follows the run while it is active.

import { useEffect, useMemo, useState } from 'react';
import { Link, useHistory, useParams } from 'react-router-dom';
import { ReactFlowProvider } from '@xyflow/react';
import { ArrowLeft, Ban, Pencil, Play } from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import {
  Tabs, TabsContent, TabsList, TabsTrigger,
} from '@/components/ui/tabs';
import { DataTable, notify, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { usePlaygroundContext } from '../../hooks/app-context';
import {
  cancelRun, getPipeline, getRun, isActive, POLL_MS, startRun,
} from './api';
import { categoryColor, componentOf } from './catalog';
import { normalizeDefinition } from './graph';
import {
  formatBytes, formatCount, formatDuration, formatWhen, runDuration, stageLoads, StatusBadge, TRIGGER_LABELS,
} from './status';
import type {
  NodeRun, PipelineDefinition, PipelineRun, RunLog, RunOutput,
} from './types';
import { PipelineCanvas } from './editor/Canvas';

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="tw:min-w-28">
      <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{label}</p>
      <p className="tw:m-0 tw:text-lg tw:font-semibold tw:tabular-nums">{value}</p>
    </div>
  );
}

const STAGE_COLOR = {
  read: categoryColor('source'),
  transform: categoryColor('transform'),
  write: categoryColor('destination'),
} as const;

/** Where the run spent its time, and its partitions: the bottleneck first. */
function StagePanel({ run }: { run: PipelineRun }) {
  const loads = stageLoads(run.stats, runDuration(run));
  const parts = run.stats?.partitions;
  if (!loads.length || loads.every((l) => l.ms === 0)) return null;
  const busiest = loads.reduce((a, b) => (b.ms > a.ms ? b : a));
  return (
    <Card className="tw:py-4" data-testid="run-stages">
      <CardContent className="tw:flex tw:flex-col tw:gap-3 tw:px-4">
        <div className="tw:flex tw:flex-wrap tw:items-baseline tw:justify-between tw:gap-2">
          <p className="tw:m-0 tw:text-sm tw:font-medium">Where the time went</p>
          <p className="tw:m-0 tw:text-xs tw:text-muted-foreground" data-testid="run-bottleneck">
            {`Bottleneck: ${busiest.label.toLowerCase()} (${busiest.busy}% busy)`}
          </p>
        </div>
        {loads.map((l) => (
          <div key={l.stage} className="tw:grid tw:grid-cols-[5.5rem_1fr_9rem] tw:items-center tw:gap-3 tw:text-xs">
            <span className="tw:text-muted-foreground">{l.label}</span>
            <div className="tw:h-2 tw:overflow-hidden tw:rounded-full tw:bg-muted" role="meter" aria-label={`${l.label} busy`} aria-valuenow={l.busy} aria-valuemin={0} aria-valuemax={100}>
              <div className="tw:h-full tw:rounded-full" style={{ width: `${l.busy}%`, background: STAGE_COLOR[l.stage] }} />
            </div>
            <span className="tw:text-right tw:tabular-nums">{`${l.busy}% · ${formatDuration(l.ms)}`}</span>
          </div>
        ))}
        {parts ? (
          <p className="tw:m-0 tw:text-xs tw:text-muted-foreground tw:tabular-nums" data-testid="run-partitions">
            {`Partitions: ${formatCount(parts.done)} of ${formatCount(parts.total)} done`}
            {parts.running ? ` · ${parts.running} running` : ''}
            {parts.failed ? ` · ${parts.failed} failed` : ''}
            {` · ${parts.parallel} at the same time · ${formatCount(parts.files)} files, ${formatBytes(parts.bytes)}`}
          </p>
        ) : null}
      </CardContent>
    </Card>
  );
}

const LEVEL_CLASS: Record<RunLog['level'], string> = {
  info: 'tw:text-muted-foreground',
  warn: 'tw:text-[var(--model-amber)]',
  error: 'tw:text-destructive',
};

export function RunDetailPage() {
  const { runId } = useParams<{ runId: string }>();
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  const history = useHistory();
  const [run, setRun] = useState<PipelineRun | null>(null);
  const [definition, setDefinition] = useState<PipelineDefinition | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    setRun(null);
    setError(null);
    getRun(basePath, runId)
      .then((r) => {
        if (!live) return;
        setRun(r);
        if (r.definition) {
          setDefinition(normalizeDefinition(r.definition));
        } else {
          getPipeline(basePath, r.pipelineId).then((p) => live && setDefinition(normalizeDefinition(p.definition))).catch(() => undefined);
        }
      })
      .catch((e) => live && setError(e.message));
    return () => {
      live = false;
    };
  }, [basePath, runId]);

  // follow it while active
  useEffect(() => {
    if (!run || !isActive(run.status)) {
      return undefined;
    }
    const timer = setTimeout(() => {
      getRun(basePath, run.id).then(setRun).catch(() => setRun({ ...run }));
    }, POLL_MS);
    return () => clearTimeout(timer);
  }, [basePath, run]);

  const nodeRows = useMemo(() => {
    if (!run) return [];
    const nodes = definition?.nodes ?? [];
    const ids = nodes.length ? nodes.map((n) => n.id) : Object.keys(run.nodes ?? {});
    return ids.map((id) => {
      const n = nodes.find((x) => x.id === id);
      const metrics: NodeRun = run.nodes?.[id] ?? { status: 'pending' };
      return {
        id, name: n?.name ?? id, type: n ? componentOf(n.type)?.label ?? n.type : '', ...metrics,
      };
    });
  }, [run, definition]);

  if (error) {
    return (
      <div className="tw:p-6">
        <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>
        <Button asChild variant="link" className="tw:px-0"><Link to="/pipelines/monitor">Back to the monitor</Link></Button>
      </div>
    );
  }
  if (!run) {
    return <div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner className="tw:size-6" /></div>;
  }
  const streaming = (run.mode ?? definition?.mode) === 'streaming';
  const events = Object.values(run.nodes ?? {}).reduce((a, n) => a + (n.events ?? 0), 0);

  const again = async () => {
    setBusy(true);
    try {
      const answer = await startRun(basePath, run.pipelineId, { params: run.params });
      history.push(`/pipelines/runs/${encodeURIComponent(answer.runId)}`);
    } catch (e: any) {
      notify.error(e.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-4 tw:overflow-auto tw:p-6 tw:text-foreground" data-testid="pipeline-run-detail">
      <div className="tw:flex tw:flex-wrap tw:items-center tw:justify-between tw:gap-3">
        <div className="tw:flex tw:items-center tw:gap-2">
          <Button asChild size="icon-sm" variant="ghost" aria-label="Back to the monitor">
            <Link to="/pipelines/monitor"><ArrowLeft /></Link>
          </Button>
          <div>
            <h1 className="tw:m-0 tw:flex tw:items-center tw:gap-3 tw:text-3xl tw:font-semibold">
              {run.pipelineName ?? 'Run'}
              <StatusBadge status={run.status} />
            </h1>
            <p className="tw:m-0 tw:font-mono tw:text-xs tw:text-muted-foreground">{run.id}</p>
          </div>
        </div>
        <div className="tw:flex tw:items-center tw:gap-2">
          <Button variant="outline" asChild>
            <Link to={`/pipelines/${encodeURIComponent(run.pipelineId)}`}>
              <Pencil />
              Open pipeline
            </Link>
          </Button>
          {isActive(run.status) ? (
            <Button variant="destructive" onClick={() => cancelRun(basePath, run.id).then(() => notify.info('Cancelling the run…')).catch((e) => notify.error(e.message))}>
              <Ban />
              Cancel
            </Button>
          ) : (
            <Button onClick={again} disabled={busy}>
              {busy ? <Spinner className="tw:text-current" /> : <Play />}
              Run again
            </Button>
          )}
        </div>
      </div>

      <Card className="tw:py-4">
        <CardContent className="tw:flex tw:flex-wrap tw:gap-6 tw:px-4" data-testid="run-metrics">
          <Metric label="Trigger" value={TRIGGER_LABELS[run.trigger] ?? run.trigger} />
          <Metric label="By" value={run.runBy ?? '—'} />
          <Metric label="Started" value={formatWhen(run.startedAt ?? run.queuedAt)} />
          <Metric label="Duration" value={formatDuration(runDuration(run))} />
          <Metric label="Rows read" value={formatCount(run.rowsRead)} />
          <Metric label="Rows written" value={formatCount(run.rowsWritten)} />
          <Metric label="Bytes written" value={formatBytes(run.bytesWritten)} />
          {streaming ? <Metric label="Events" value={formatCount(events)} /> : null}
          {streaming ? <Metric label="Events per second" value={run.eventsPerSecond == null ? '—' : formatCount(Math.round(run.eventsPerSecond))} /> : null}
          <Metric label="Version" value={`v${run.pipelineVersion}`} />
        </CardContent>
      </Card>

      <StagePanel run={run} />

      {run.error ? <Alert variant="destructive" data-testid="run-error"><AlertDescription className="tw:whitespace-pre-wrap">{run.error}</AlertDescription></Alert> : null}

      {definition ? (
        <div className="tw:h-80 tw:shrink-0 tw:overflow-hidden tw:rounded-lg tw:border tw:bg-card" data-testid="run-dag">
          <ReactFlowProvider>
            <PipelineCanvas definition={definition} selected={selected} runNodes={run.nodes} readOnly onSelect={setSelected} />
          </ReactFlowProvider>
        </div>
      ) : null}

      <Tabs defaultValue="components">
        <TabsList>
          <TabsTrigger value="components">Components</TabsTrigger>
          <TabsTrigger value="logs">{`Logs${run.logs?.length ? ` (${run.logs.length})` : ''}`}</TabsTrigger>
          <TabsTrigger value="outputs">{`Outputs${run.outputs?.length ? ` (${run.outputs.length})` : ''}`}</TabsTrigger>
          {Object.keys(run.params ?? {}).length ? <TabsTrigger value="params">Parameters</TabsTrigger> : null}
        </TabsList>
        <TabsContent value="components">
          <DataTable
            rows={nodeRows}
            rowKey="id"
            selectedKey={selected}
            onRowClick={(r) => setSelected(r.id)}
            columns={[
              { key: 'name', title: 'Component', render: (_v, r) => <span className="tw:font-medium">{r.name}</span> },
              { key: 'type', title: 'Type', render: (_v, r) => <span className="tw:text-xs tw:text-muted-foreground">{r.type}</span> },
              { key: 'status', title: 'Status', render: (_v, r) => <StatusBadge status={r.status} /> },
              {
                key: 'rows', title: 'Rows', align: 'right', render: (_v, r) => formatCount(r.rows),
              },
              ...(streaming ? [
                {
                  key: 'events', title: 'Events', align: 'right' as const, render: (_v: unknown, r: any) => formatCount(r.events),
                },
                {
                  key: 'windows', title: 'Windows', align: 'right' as const, render: (_v: unknown, r: any) => formatCount(r.windows),
                },
              ] : []),
              {
                key: 'duration', title: 'Duration', align: 'right', render: (_v, r) => formatDuration(r.durationMs),
              },
              { key: 'error', title: 'Error', render: (_v, r) => (r.error ? <span className="tw:text-xs tw:text-destructive">{r.error}</span> : null) },
            ]}
          />
        </TabsContent>
        <TabsContent value="logs">
          {run.logs?.length ? (
            <ol className="tw:m-0 tw:max-h-96 tw:list-none tw:overflow-auto tw:rounded-md tw:bg-muted tw:p-3 tw:font-mono tw:text-xs" data-testid="run-logs">
              {run.logs.map((l, i) => (
                // eslint-disable-next-line react/no-array-index-key
                <li key={i} className="tw:flex tw:gap-3">
                  <span className="tw:shrink-0 tw:text-muted-foreground">{l.at.slice(11, 23)}</span>
                  <span className={cn('tw:w-10 tw:shrink-0 tw:uppercase', LEVEL_CLASS[l.level])}>{l.level}</span>
                  {l.node ? <span className="tw:shrink-0 tw:text-muted-foreground">{`[${definition?.nodes.find((n) => n.id === l.node)?.name ?? l.node}]`}</span> : null}
                  <span className="tw:whitespace-pre-wrap">{l.message}</span>
                </li>
              ))}
            </ol>
          ) : <p className="tw:text-sm tw:text-muted-foreground">No log.</p>}
        </TabsContent>
        <TabsContent value="outputs">
          <DataTable<RunOutput & { key: string }>
            rows={(run.outputs ?? []).map((o, i) => ({ ...o, key: `${o.node}-${i}` }))}
            rowKey="key"
            emptyText="Nothing written"
            columns={[
              { key: 'node', title: 'Component', render: (_v, o) => definition?.nodes.find((n) => n.id === o.node)?.name ?? o.node },
              { key: 'kind', title: 'Kind', render: (_v, o) => o.kind },
              {
                key: 'where',
                title: 'Where',
                render: (_v, o) => (o.kind === 'storage' ? (
                  <Link to="/storage" className="tw:font-mono tw:text-xs">{o.path ?? o.name}</Link>
                ) : <span className="tw:font-mono tw:text-xs">{o.connection ? `${o.connection} · ${o.table ?? ''}` : o.table ?? o.name}</span>),
              },
              {
                key: 'rows', title: 'Rows', align: 'right', render: (_v, o) => formatCount(o.rows),
              },
              {
                key: 'bytes', title: 'Size', align: 'right', render: (_v, o) => formatBytes(o.bytes),
              },
            ]}
          />
        </TabsContent>
        <TabsContent value="params">
          <dl className="tw:m-0 tw:grid tw:grid-cols-[auto_1fr] tw:gap-x-6 tw:gap-y-1 tw:text-sm">
            {Object.entries(run.params ?? {}).map(([k, v]) => (
              <div key={k} className="tw:contents">
                <dt className="tw:font-mono tw:text-muted-foreground">{k}</dt>
                <dd className="tw:m-0 tw:font-mono">{v}</dd>
              </div>
            ))}
          </dl>
        </TabsContent>
      </Tabs>
    </div>
  );
}

export default RunDetailPage;
