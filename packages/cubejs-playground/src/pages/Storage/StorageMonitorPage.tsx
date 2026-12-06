import {
  ReactNode, useCallback, useEffect, useMemo, useRef, useState,
} from 'react';
import { Redirect } from 'react-router-dom';
import {
  Area, AreaChart, CartesianGrid, ComposedChart, Legend, Line, matchByDataKey, ResponsiveContainer, Tooltip, XAxis, YAxis,
} from 'recharts';
import {
  Boxes, CircleCheck, CircleX, Files, Gauge, HardDrive, Pause, Play, Server, Trash2,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { Column, DataTable, EmptyState, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { usePlaygroundContext, useRbac } from '../../hooks';
import { DASHBOARD_COLORS, readableColor } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { Content, Header } from '../components/Ui';
import {
  formatBytes, formatClock, formatMs, formatNumber, formatPercent,
} from '../Dashboard/metrics';
import {
  fetchMonitor, mergeMonitor, MONITOR_DEFAULT_REFRESH_S, MonitorDatanode, MonitorSample, MonitorSnapshot,
  STORAGE_PATH, StorageError,
} from './storageApi';

const AXIS = { stroke: 'currentColor', fontSize: 11, tickLine: false, axisLine: false } as const;
const GRID = { stroke: 'currentColor', strokeOpacity: 0.12, vertical: false } as const;
const TOOLTIP_STYLE = {
  background: 'var(--popover, #fff)',
  color: 'var(--popover-foreground, #111)',
  border: '1px solid var(--border, #ddd)',
  borderRadius: 8,
  fontSize: 12,
};
// The charts show the last minute, ticks every 15 s, and slide: each point
// keeps its identity (its time) and moves left at a steady pace that ends as
// the next sample arrives, so an update reads as motion rather than a redraw.
const WINDOW_MS = 60_000;
const TICK_MS = 15_000;
// Older samples drawn past the left edge (clipped), so the curve enters smoothly.
const STREAM_PAD = 2;
// `isAnimationActive` stays 'auto', so reduced motion turns it off.
const streamOf = (refreshSeconds: number) => ({
  animationDuration: Math.max(400, refreshSeconds * 1000 - 100),
  animationEasing: 'linear',
  animationMatchBy: matchByDataKey('ts'),
} as const);
const clockLabel = (ts: any) => formatClock(Number(ts));
const known = (v: number | null | undefined): v is number => typeof v === 'number' && Number.isFinite(v);

/** "12 s ago", "3 min ago"… */
export function ago(ts: number | null | undefined, now: number): string {
  if (!known(ts)) return '—';
  const s = Math.max(0, Math.round((now - ts) / 1000));
  if (s < 60) return `${s} s ago`;
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

const ratio = (part: number | null | undefined, whole: number | null | undefined) => (known(part) && known(whole) && whole > 0 ? (part / whole) * 100 : null);

function useDocumentHidden() {
  const [hidden, setHidden] = useState(() => typeof document !== 'undefined' && document.hidden);
  useEffect(() => {
    const update = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);
  return hidden;
}

type MonitorError = { status?: number; message: string };

/**
 * Polls the monitor every `refreshSeconds` (the server's), for the samples after
 * the last kept one; stops while paused or while the tab is hidden, and keeps
 * the data through a failure.
 */
function useStorageMonitor(paused: boolean) {
  const context = usePlaygroundContext();
  const basePath = (context?.basePath || '').replace(/\/$/, '');
  const hidden = useDocumentHidden();
  const [data, setData] = useState<MonitorSnapshot | null>(null);
  const [error, setError] = useState<MonitorError | null>(null);
  const [updatedAt, setUpdatedAt] = useState<number | null>(null);
  const kept = useRef<MonitorSnapshot | null>(null);
  const forbidden = useRef(false);

  useEffect(() => {
    kept.current = null;
    forbidden.current = false;
    setData(null);
    setError(null);
  }, [basePath]);

  useEffect(() => {
    if (paused || hidden || forbidden.current) return undefined;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = async () => {
      const prev = kept.current;
      const since = prev?.samples.length ? prev.samples[prev.samples.length - 1].at : null;
      try {
        const next = await fetchMonitor(basePath, since);
        if (!live) return;
        kept.current = mergeMonitor(kept.current, next);
        setData(kept.current);
        setError(null);
        setUpdatedAt(Date.now());
      } catch (e: any) {
        if (!live) return;
        const status = (e as StorageError)?.status;
        if (status === 403) forbidden.current = true;
        setError({ status, message: e?.message || 'Could not read the storage monitor' });
      }
      if (live && !forbidden.current) {
        const secs = kept.current?.refreshSeconds || MONITOR_DEFAULT_REFRESH_S;
        timer = setTimeout(load, secs * 1000);
      }
    };
    load();
    return () => {
      live = false;
      if (timer) clearTimeout(timer);
    };
  }, [basePath, paused, hidden]);

  return {
    data, error, updatedAt, hidden,
  };
}

function Kpi({
  label, value, hint, icon, alert,
}: { label: string; value: string; hint?: ReactNode; icon?: ReactNode; alert?: boolean }) {
  return (
    <Card className="tw:gap-1 tw:py-4" data-testid="storage-kpi">
      <CardContent className="tw:relative tw:px-4">
        {icon ? (
          <span
            className={cn(
              'tw:absolute tw:right-3 tw:top-0 tw:flex tw:size-8 tw:items-center tw:justify-center tw:rounded-full tw:[&_svg]:size-4',
              alert ? 'tw:bg-destructive/15 tw:text-destructive' : 'tw:bg-primary/15 tw:text-primary'
            )}
            aria-hidden="true"
          >
            {icon}
          </span>
        ) : null}
        <div className="tw:text-xs tw:text-muted-foreground">{label}</div>
        <div className={cn('tw:mt-1 tw:text-2xl tw:font-semibold tw:tabular-nums', alert && 'tw:text-destructive')}>{value}</div>
        {hint ? <div className="tw:text-xs tw:text-muted-foreground">{hint}</div> : null}
      </CardContent>
    </Card>
  );
}

function ChartCard({ title, children, className }: { title: string; children: ReactNode; className?: string }) {
  return (
    <Card className={cn('tw:gap-2 tw:py-4', className)} data-testid="storage-chart">
      <CardHeader className="tw:px-4">
        <CardTitle className="tw:text-sm tw:font-medium">{title}</CardTitle>
      </CardHeader>
      <CardContent className="tw:h-56 tw:px-2 tw:text-muted-foreground">
        <ResponsiveContainer width="100%" height="100%">{children as any}</ResponsiveContainer>
      </CardContent>
    </Card>
  );
}

/** A vertical fade of `color`, from `top` opacity down to almost nothing. */
function fade(id: string, color: string, top = 0.45) {
  return (
    <linearGradient key={id} id={id} x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stopColor={color} stopOpacity={top} />
      <stop offset="95%" stopColor={color} stopOpacity={0.02} />
    </linearGradient>
  );
}

function timeAxis(domain: [number, number]) {
  const ticks: number[] = [];
  for (let t = Math.ceil(domain[0] / TICK_MS) * TICK_MS; t <= domain[1]; t += TICK_MS) ticks.push(t);
  return (
    <XAxis dataKey="ts" type="number" scale="time" domain={domain} allowDataOverflow ticks={ticks} interval={0} tickFormatter={clockLabel} {...AXIS} />
  );
}

/** Used of capacity, as a bar and its numbers. */
function UsageBar({ used, capacity }: { used: number | null | undefined; capacity: number | null | undefined }) {
  const pct = ratio(used, capacity);
  return (
    <div className="tw:min-w-40">
      <div className="tw:h-1.5 tw:w-full tw:overflow-hidden tw:rounded-full tw:bg-muted" aria-hidden="true">
        <div className={cn('tw:h-full tw:rounded-full', (pct ?? 0) >= 90 ? 'tw:bg-destructive' : 'tw:bg-primary')} style={{ width: `${Math.min(100, pct ?? 0)}%` }} />
      </div>
      <div className="tw:mt-1 tw:text-xs tw:text-muted-foreground tw:tabular-nums">
        {formatBytes(used)} of {formatBytes(capacity)} ({formatPercent(pct)})
      </div>
    </div>
  );
}

function StateTag({ value, good }: { value: string | null; good: string }) {
  if (!value) return <span>—</span>;
  return (
    <span className={cn('tw:rounded tw:px-1.5 tw:py-0.5 tw:text-xs tw:font-medium', value === good ? 'tw:bg-primary/15 tw:text-primary' : 'tw:bg-destructive/15 tw:text-destructive')}>
      {value}
    </span>
  );
}

/** Missing and under-replicated containers, in red when there are any. */
function ContainerHealth({ last }: { last: MonitorSample }) {
  const bad = (v: number | null) => known(v) && v > 0;
  return (
    <>
      <span className={cn(bad(last.missingContainers) && 'tw:font-medium tw:text-destructive')} data-testid="missing-containers">
        {formatNumber(last.missingContainers)} missing
      </span>
      {' · '}
      <span className={cn(bad(last.underReplicated) && 'tw:font-medium tw:text-destructive')}>
        {formatNumber(last.underReplicated)} under-replicated
      </span>
    </>
  );
}

export function StorageMonitorPage() {
  const surface = useThemeColor('--pg-surface');
  const [BLUE, TEAL, AMBER, RED, VIOLET, SKY] = useMemo(
    () => [DASHBOARD_COLORS.blue, DASHBOARD_COLORS.teal, DASHBOARD_COLORS.amber, DASHBOARD_COLORS.red, DASHBOARD_COLORS.violet, DASHBOARD_COLORS.sky]
      .map((c) => readableColor(c, surface)),
    [surface]
  );
  const [paused, setPaused] = useState(false);
  const {
    data, error, updatedAt, hidden,
  } = useStorageMonitor(paused);
  const togglePause = useCallback(() => setPaused((p) => !p), []);

  const last = data?.samples.length ? data.samples[data.samples.length - 1] : null;
  const now = last?.at ?? Date.now();
  const refresh = data?.refreshSeconds ?? MONITOR_DEFAULT_REFRESH_S;
  // One sample behind the newest, which enters from the right edge.
  const domain = useMemo<[number, number]>(() => {
    const end = now - refresh * 1000;
    return [end - WINDOW_MS, end];
  }, [now, refresh]);
  const samples = useMemo(() => {
    const all = (data?.samples ?? []).map((s) => ({ ...s, ts: s.at }));
    const first = all.findIndex((s) => s.ts > domain[0]);
    return first < 0 ? all.slice(-STREAM_PAD) : all.slice(Math.max(0, first - STREAM_PAD));
  }, [data, domain]);
  const STREAM = useMemo(() => streamOf(refresh), [refresh]);
  const down = last ? !last.up || last.s3Up === false : false;
  const off = !data && error?.status === 503;
  const forbidden = error?.status === 403;
  const stopped = paused || hidden;

  const columns: Column<MonitorDatanode>[] = [
    { key: 'hostname', title: 'Host', render: (_v, d) => <span className="tw:font-medium">{d.hostname || d.uuid}</span> },
    { key: 'state', title: 'State', render: (_v, d) => <StateTag value={d.state} good="HEALTHY" /> },
    { key: 'opState', title: 'Operational', render: (_v, d) => <StateTag value={d.opState} good="IN_SERVICE" /> },
    { key: 'heartbeat', title: 'Last heartbeat', render: (_v, d) => <span title={known(d.lastHeartbeat) ? new Date(d.lastHeartbeat).toLocaleString() : undefined}>{ago(d.lastHeartbeat, Date.now())}</span> },
    { key: 'usage', title: 'Used / capacity', render: (_v, d) => <UsageBar used={d.storageReport?.used} capacity={d.storageReport?.capacity} /> },
    { key: 'containers', title: 'Containers', align: 'right', render: (_v, d) => `${formatNumber(d.containers)} (${formatNumber(d.openContainers)} open)` },
    { key: 'version', title: 'Version', render: (_v, d) => d.version || '—' },
  ];

  return (
    <div className="pg-plain-buttons tw:text-foreground">
      <Header className="tw:flex tw:flex-wrap tw:items-center tw:justify-between tw:gap-3">
        <div>
          <h1 className="tw:text-3xl tw:font-semibold">Storage Monitor</h1>
          <p className="tw:flex tw:items-center tw:gap-2 tw:text-sm tw:text-muted-foreground" data-testid="storage-live">
            <span className="tw:relative tw:flex tw:size-2" aria-hidden="true">
              {!stopped && !error ? <span className="tw:absolute tw:inline-flex tw:size-full tw:animate-ping tw:rounded-full tw:bg-primary tw:opacity-60" /> : null}
              <span className={cn('tw:relative tw:inline-flex tw:size-2 tw:rounded-full', error ? 'tw:bg-destructive' : stopped ? 'tw:bg-muted-foreground' : 'tw:bg-primary')} />
            </span>
            {paused ? 'Paused' : hidden ? 'Paused while hidden' : error ? 'Not receiving' : 'Live'}
            {' · object storage, every '}
            {refresh}
            {' s'}
            {updatedAt ? ` · updated ${formatClock(updatedAt)}` : ''}
          </p>
        </div>
        <Button type="button" variant="outline" size="sm" onClick={togglePause} aria-pressed={paused} data-testid="storage-pause">
          {paused ? <Play /> : <Pause />}
          {paused ? 'Resume' : 'Pause'}
        </Button>
      </Header>
      <Content className="tw:pb-12">
        {forbidden ? (
          <EmptyState className="tw:mt-6">
            <div data-testid="storage-monitor-forbidden">The storage monitor is for platform admins only.</div>
          </EmptyState>
        ) : null}

        {off ? (
          <EmptyState className="tw:mt-6">
            <div data-testid="storage-monitor-off">
              <div className="tw:font-medium tw:text-foreground">The storage monitor is off</div>
              <div className="tw:mt-1 tw:text-sm">{error?.message}</div>
            </div>
          </EmptyState>
        ) : null}

        {error && !off && !forbidden ? (
          <div
            role="alert"
            data-testid="storage-monitor-error"
            className="tw:mb-4 tw:rounded-md tw:border tw:border-destructive/40 tw:bg-destructive/10 tw:px-3 tw:py-2 tw:text-sm tw:text-destructive"
          >
            Could not read the storage monitor: {error.message}
          </div>
        ) : null}

        {!data && !error ? <EmptyState><Spinner className="tw:mx-auto" /></EmptyState> : null}

        {data && !last && !forbidden ? <EmptyState className="tw:mt-6">The first sample arrives in a few seconds</EmptyState> : null}

        {data && last && !forbidden ? (
          <>
            <div className="tw:grid tw:grid-cols-2 tw:gap-3 tw:md:grid-cols-4 tw:2xl:grid-cols-7">
              <Kpi
                icon={down ? <CircleX /> : <CircleCheck />}
                alert={down}
                label="Status"
                value={down ? 'Down' : 'Up'}
                hint={down ? (last.error || (last.s3Up === false ? 'S3 gateway not answering' : 'Not answering')) : 'Storage and S3 gateway up'}
              />
              <Kpi
                icon={<Server />}
                alert={known(last.healthyDatanodes) && known(last.datanodes) && last.healthyDatanodes < last.datanodes}
                label="Datanodes healthy"
                value={`${formatNumber(last.healthyDatanodes)} / ${formatNumber(last.datanodes)}`}
                hint={`${formatNumber(last.pipelines)} pipelines`}
              />
              <Kpi
                icon={<HardDrive />}
                label="Capacity used"
                value={formatPercent(ratio(last.used, last.capacity))}
                hint={`${formatBytes(last.used)} of ${formatBytes(last.capacity)}`}
              />
              <Kpi icon={<Files />} label="Files in STORAGE" value={formatNumber(last.bucketKeys)} hint={formatBytes(last.bucketBytes)} />
              <Kpi icon={<Gauge />} label="S3 latency" value={formatMs(last.s3LatencyMs)} />
              <Kpi
                icon={<Boxes />}
                alert={(last.missingContainers ?? 0) > 0 || (last.underReplicated ?? 0) > 0}
                label="Containers (open / total)"
                value={`${formatNumber(last.openContainers)} / ${formatNumber(last.containers)}`}
                hint={<ContainerHealth last={last} />}
              />
              <Kpi
                icon={<Trash2 />}
                label="Keys pending deletion"
                value={formatNumber(last.keysPendingDeletion)}
                hint={`${formatNumber(last.openKeys)} open keys`}
              />
            </div>

            <div className="tw:mt-4 tw:grid tw:grid-cols-1 tw:gap-4 tw:lg:grid-cols-2">
              <ChartCard title="Operations per minute" className="tw:lg:col-span-2">
                <AreaChart data={samples}>
                  <defs>
                    {fade('sm-writes', BLUE, 0.3)}
                    {fade('sm-reads', TEAL, 0.3)}
                    {fade('sm-deletes', AMBER, 0.3)}
                    {fade('sm-lists', VIOLET, 0.3)}
                    {fade('sm-failures', RED, 0.3)}
                  </defs>
                  <CartesianGrid {...GRID} />
                  {timeAxis(domain)}
                  <YAxis width={40} {...AXIS} />
                  <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => Number(v).toFixed(1)} />
                  <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                  <Area type="monotone" name="Writes" dataKey="writesPerMin" stroke={BLUE} fill="url(#sm-writes)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                  <Area type="monotone" name="Reads" dataKey="readsPerMin" stroke={TEAL} fill="url(#sm-reads)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                  <Area type="monotone" name="Deletes" dataKey="deletesPerMin" stroke={AMBER} fill="url(#sm-deletes)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                  <Area type="monotone" name="Lists" dataKey="listsPerMin" stroke={VIOLET} fill="url(#sm-lists)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                  <Area type="monotone" name="Failures" dataKey="failuresPerMin" stroke={RED} fill="url(#sm-failures)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                </AreaChart>
              </ChartCard>

              <ChartCard title="S3 latency">
                <AreaChart data={samples}>
                  <defs>{fade('sm-latency', SKY)}</defs>
                  <CartesianGrid {...GRID} />
                  {timeAxis(domain)}
                  <YAxis width={52} tickFormatter={(v) => formatMs(v)} {...AXIS} />
                  <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => formatMs(Number(v))} />
                  <Area type="monotone" name="Latency" dataKey="s3LatencyMs" stroke={SKY} fill="url(#sm-latency)" fillOpacity={1} dot={false} strokeWidth={2} {...STREAM} />
                </AreaChart>
              </ChartCard>

              <ChartCard title="Storage space (used, committed, capacity)">
                <AreaChart data={samples}>
                  <defs>
                    {fade('sm-used', BLUE)}
                    {fade('sm-committed', AMBER, 0.3)}
                  </defs>
                  <CartesianGrid {...GRID} />
                  {timeAxis(domain)}
                  <YAxis width={64} tickFormatter={(v) => formatBytes(v)} {...AXIS} />
                  <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => formatBytes(Number(v))} />
                  <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                  <Area type="monotone" name="Used" dataKey="used" stroke={BLUE} fill="url(#sm-used)" fillOpacity={1} {...STREAM} />
                  <Area type="monotone" name="Committed" dataKey="committed" stroke={AMBER} fill="url(#sm-committed)" fillOpacity={1} {...STREAM} />
                  <Area type="monotone" name="Capacity" dataKey="capacity" stroke={SKY} fill="none" strokeDasharray="4 3" {...STREAM} />
                </AreaChart>
              </ChartCard>

              <ChartCard title="Host disk">
                <AreaChart data={samples}>
                  <defs>{fade('sm-disk', VIOLET)}</defs>
                  <CartesianGrid {...GRID} />
                  {timeAxis(domain)}
                  <YAxis width={64} tickFormatter={(v) => formatBytes(v)} {...AXIS} />
                  <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => formatBytes(Number(v))} />
                  <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                  <Area type="monotone" name="Used" dataKey="filesystemUsed" stroke={VIOLET} fill="url(#sm-disk)" fillOpacity={1} {...STREAM} />
                  <Area type="monotone" name="Capacity" dataKey="filesystemCapacity" stroke={SKY} fill="none" strokeDasharray="4 3" {...STREAM} />
                </AreaChart>
              </ChartCard>

              <ChartCard title="STORAGE bucket (size and files)">
                <ComposedChart data={samples}>
                  <defs>{fade('sm-bucket', TEAL)}</defs>
                  <CartesianGrid {...GRID} />
                  {timeAxis(domain)}
                  <YAxis yAxisId="bytes" width={64} tickFormatter={(v) => formatBytes(v)} {...AXIS} />
                  <YAxis yAxisId="keys" orientation="right" width={40} allowDecimals={false} {...AXIS} />
                  <Tooltip
                    contentStyle={TOOLTIP_STYLE}
                    labelFormatter={clockLabel}
                    formatter={(v: any, name: any) => [name === 'Size' ? formatBytes(Number(v)) : formatNumber(Number(v)), name]}
                  />
                  <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                  <Area yAxisId="bytes" type="monotone" name="Size" dataKey="bucketBytes" stroke={TEAL} fill="url(#sm-bucket)" fillOpacity={1} {...STREAM} />
                  <Line yAxisId="keys" type="stepAfter" name="Files" dataKey="bucketKeys" stroke={BLUE} dot={false} strokeWidth={2} {...STREAM} />
                </ComposedChart>
              </ChartCard>
            </div>

            <h2 className="tw:mb-2 tw:mt-6 tw:text-base tw:font-semibold">Datanodes</h2>
            <DataTable rows={data.datanodes} rowKey={(d) => d.uuid || d.hostname} columns={columns} emptyText="No datanode reported" />
          </>
        ) : null}
      </Content>
    </div>
  );
}

/** `/storage`: the monitor for platform admins; anyone else goes to the files. */
export function StorageMonitorRoute() {
  const { isAdmin } = useRbac();
  return isAdmin ? <StorageMonitorPage /> : <Redirect to={STORAGE_PATH} />;
}
