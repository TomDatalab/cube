// The monitor: how the workspace's pipelines ran over the last days (KPIs and
// runs per day by status) and every run, filtered by status, pipeline and
// trigger. It refreshes on its own while a run is queued or running.

import { useCallback, useEffect, useMemo, useState } from 'react';
import { Link, useHistory, useLocation } from 'react-router-dom';
import { ArrowLeft, RefreshCw } from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { SimpleSelect } from '@/components/kit';

import { usePlaygroundContext } from '../../hooks/app-context';
import { useWorkspace } from '../../hooks/workspace';
import {
  isActive, listPipelines, listRuns, runStats,
} from './api';
import { RunsTable } from './editor/dialogs';
import {
  formatCount, formatDuration, RUN_STATUSES, STATUS_LOOK, TRIGGER_LABELS,
} from './status';
import type {
  Pipeline, PipelineRun, RunStats, RunStatus, RunTrigger,
} from './types';

export const MONITOR_POLL_MS = 3000;

function Kpi({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <Card className="tw:gap-1 tw:py-4">
      <CardContent className="tw:px-4">
        <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{label}</p>
        <p className="tw:m-0 tw:text-2xl tw:font-semibold tw:tabular-nums">{value}</p>
        {hint ? <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{hint}</p> : null}
      </CardContent>
    </Card>
  );
}

/** Runs per day, stacked by status: one bar per day, its parts described for screen readers. */
export function RunsPerDay({ stats }: { stats: RunStats }) {
  const max = Math.max(1, ...stats.perDay.map((d) => Object.values(d.byStatus).reduce((a, b) => a + (b ?? 0), 0)));
  const shown: RunStatus[] = ['succeeded', 'failed', 'cancelled', 'running', 'queued'];
  return (
    <figure className="tw:m-0 tw:flex tw:flex-col tw:gap-2" data-testid="runs-per-day">
      <figcaption className="tw:text-sm tw:font-medium">Runs per day</figcaption>
      <div className="tw:flex tw:h-36 tw:items-end tw:gap-1" role="list">
        {stats.perDay.map((d) => {
          const total = Object.values(d.byStatus).reduce((a, b) => a + (b ?? 0), 0);
          const parts = shown.filter((s) => d.byStatus[s]);
          const description = `${d.day}: ${total} runs${parts.length ? ` (${parts.map((s) => `${d.byStatus[s]} ${STATUS_LOOK[s].label.toLowerCase()}`).join(', ')})` : ''}`;
          return (
            <div key={d.day} role="listitem" aria-label={description} title={description} className="tw:flex tw:h-full tw:min-w-0 tw:flex-1 tw:flex-col tw:justify-end">
              <div className="tw:flex tw:flex-col-reverse tw:overflow-hidden tw:rounded-sm" style={{ height: `${(total / max) * 100}%` }}>
                {parts.map((s) => (
                  <div key={s} style={{ flexGrow: d.byStatus[s], background: STATUS_LOOK[s].color, minHeight: 2 }} />
                ))}
              </div>
            </div>
          );
        })}
      </div>
      <div className="tw:flex tw:gap-1 tw:text-[10px] tw:text-muted-foreground">
        {stats.perDay.map((d, i) => (
          <span key={d.day} className="tw:min-w-0 tw:flex-1 tw:truncate tw:text-center">
            {i % Math.ceil(stats.perDay.length / 7) === 0 ? d.day.slice(5) : ''}
          </span>
        ))}
      </div>
      <div className="tw:flex tw:flex-wrap tw:gap-3 tw:text-xs">
        {shown.map((s) => (
          <span key={s} className="tw:flex tw:items-center tw:gap-1">
            <span className="tw:size-2 tw:rounded-sm" style={{ background: STATUS_LOOK[s].color }} />
            {STATUS_LOOK[s].label}
          </span>
        ))}
      </div>
    </figure>
  );
}

export function MonitorPage() {
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  const workspace = useWorkspace();
  const location = useLocation();
  const history = useHistory();
  const query = new URLSearchParams(location.search);
  const [status, setStatus] = useState<RunStatus | undefined>((query.get('status') as RunStatus) || undefined);
  const [pipeline, setPipeline] = useState<string | undefined>(query.get('pipeline') || undefined);
  const [trigger, setTrigger] = useState<RunTrigger | undefined>((query.get('trigger') as RunTrigger) || undefined);
  const [days, setDays] = useState(14);
  const [runs, setRuns] = useState<PipelineRun[] | null>(null);
  const [stats, setStats] = useState<RunStats | null>(null);
  const [pipelines, setPipelines] = useState<Pipeline[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);

  useEffect(() => {
    listPipelines(basePath).then(setPipelines).catch(() => undefined);
  }, [basePath, workspace]);

  const load = useCallback(async () => {
    try {
      const [r, s] = await Promise.all([
        listRuns(basePath, {
          status, pipeline, trigger, limit: 200,
        }),
        runStats(basePath, days),
      ]);
      setRuns(r);
      setStats(s);
      setError(null);
    } catch (e: any) {
      setRuns((old) => old ?? []);
      setError(e.message);
    }
  }, [basePath, status, pipeline, trigger, days]);

  useEffect(() => {
    void load();
  }, [load, tick, workspace]);

  const active = (runs ?? []).some((r) => isActive(r.status));
  useEffect(() => {
    if (!active) {
      return undefined;
    }
    const timer = setInterval(() => setTick((t) => t + 1), MONITOR_POLL_MS);
    return () => clearInterval(timer);
  }, [active]);

  // the filters stay in the address, so a link can share them
  useEffect(() => {
    const q = new URLSearchParams();
    if (status) q.set('status', status);
    if (pipeline) q.set('pipeline', pipeline);
    if (trigger) q.set('trigger', trigger);
    const search = q.toString() ? `?${q}` : '';
    if (search !== location.search) {
      history.replace({ pathname: location.pathname, search });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, pipeline, trigger]);

  const names = useMemo(() => new Map(pipelines.map((p) => [p.id, p.name])), [pipelines]);
  const shown = useMemo(() => (runs ?? []).map((r) => ({ ...r, pipelineName: r.pipelineName ?? names.get(r.pipelineId) ?? r.pipelineId })), [runs, names]);

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-4 tw:overflow-auto tw:p-6 tw:text-foreground" data-testid="pipelines-monitor">
      <div className="tw:flex tw:flex-wrap tw:items-center tw:justify-between tw:gap-3">
        <div className="tw:flex tw:items-center tw:gap-2">
          <Button asChild size="icon-sm" variant="ghost" aria-label="All pipelines">
            <Link to="/pipelines"><ArrowLeft /></Link>
          </Button>
          <div>
            <h1 className="tw:m-0 tw:text-3xl tw:font-semibold">Pipeline monitor</h1>
            <p className="tw:m-0 tw:text-sm tw:text-muted-foreground">
              {active ? 'Runs in progress: refreshing every few seconds.' : 'Every run of the workspace\'s pipelines.'}
            </p>
          </div>
        </div>
        <div className="tw:flex tw:items-center tw:gap-2">
          <SimpleSelect
            size="sm"
            value={String(days)}
            options={[{ value: '7', label: 'Last 7 days' }, { value: '14', label: 'Last 14 days' }, { value: '30', label: 'Last 30 days' }]}
            onChange={(v) => setDays(Number(v ?? 14))}
          />
          <Button size="sm" variant="outline" onClick={() => setTick((t) => t + 1)}>
            <RefreshCw />
            Refresh
          </Button>
        </div>
      </div>
      {error ? <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert> : null}
      {stats ? (
        <>
          <div className="tw:grid tw:grid-cols-2 tw:gap-3 tw:lg:grid-cols-5" data-testid="monitor-kpis">
            <Kpi label="Runs" value={formatCount(stats.total)} hint={`Last ${stats.days} days`} />
            <Kpi label="Success rate" value={stats.successRate == null ? '—' : `${Math.round(stats.successRate * 1000) / 10}%`} />
            <Kpi label="Failed" value={formatCount(stats.byStatus.failed ?? 0)} />
            <Kpi label="Rows written" value={formatCount(stats.rowsWritten)} />
            <Kpi label="Average duration" value={formatDuration(stats.avgDurationMs)} />
          </div>
          <Card className="tw:py-4">
            <CardContent className="tw:px-4">
              <RunsPerDay stats={stats} />
            </CardContent>
          </Card>
        </>
      ) : null}
      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2" data-testid="monitor-filters">
        <div className="tw:w-44">
          <SimpleSelect
            size="sm"
            allowClear
            placeholder="Any status"
            value={status}
            options={RUN_STATUSES.map((s) => ({ value: s, label: STATUS_LOOK[s].label }))}
            onChange={(v) => setStatus((v || undefined) as RunStatus | undefined)}
          />
        </div>
        <div className="tw:w-60">
          <SimpleSelect
            size="sm"
            allowClear
            placeholder="Any pipeline"
            value={pipeline}
            options={pipelines.map((p) => ({ value: p.id, label: p.name }))}
            onChange={(v) => setPipeline(v || undefined)}
          />
        </div>
        <div className="tw:w-40">
          <SimpleSelect
            size="sm"
            allowClear
            placeholder="Any trigger"
            value={trigger}
            options={(Object.keys(TRIGGER_LABELS) as RunTrigger[]).map((t) => ({ value: t, label: TRIGGER_LABELS[t] }))}
            onChange={(v) => setTrigger((v || undefined) as RunTrigger | undefined)}
          />
        </div>
      </div>
      <RunsTable runs={shown} loading={runs == null} />
    </div>
  );
}

export default MonitorPage;
