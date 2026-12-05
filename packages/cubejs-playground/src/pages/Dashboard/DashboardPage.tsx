import {
  ReactNode, useEffect, useMemo, useRef, useState,
} from 'react';
import {
  Area, AreaChart, Bar, BarChart, CartesianGrid, Legend, Line, LineChart,
  matchByDataKey, ResponsiveContainer, Tooltip, XAxis, YAxis,
} from 'recharts';

import {
  Activity, Clock, Cpu, MemoryStick, Timer, TriangleAlert,
} from 'lucide-react';

import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import { EmptyState, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { usePlaygroundContext } from '../../hooks';
import { DASHBOARD_COLORS, readableColor } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import '../Explorer/grid.css';
import { authHeaders } from '../../shared/auth';
import { apiFetch } from '../../shared/helpers';
import { Content, Header } from '../components/Ui';
import {
  coreUsage, formatBytes, formatClock, formatMs, formatNumber, formatPercent, formatRate, formatUptime,
  mergeSnapshot, metricsUrl, MetricsSnapshot, OTHER_ROUTES, POLL_MS, requestsByRoute, routeSeries, STREAM_MS, streamDomain,
  streamSamples, streamTicks, summarize, WindowMinutes, WINDOWS, windowSamples,
} from './metrics';


const AXIS = { stroke: 'currentColor', fontSize: 11, tickLine: false, axisLine: false } as const;
const GRID = { stroke: 'currentColor', strokeOpacity: 0.12, vertical: false } as const;
const TOOLTIP_STYLE = {
  background: 'var(--popover, #fff)',
  color: 'var(--popover-foreground, #111)',
  border: '1px solid var(--border, #ddd)',
  borderRadius: 8,
  fontSize: 12,
};
const clockLabel = (ts: any) => formatClock(Number(ts));
// The ticks fall on whole minutes: HH:MM; in the last minute, every 15 s: HH:MM:SS.
const minuteLabel = (ts: any) => formatClock(Number(ts)).slice(0, 5);
const secondLabel = (ts: any) => formatClock(Number(ts));
// Said where the requests would be drawn when there are none: the Monitor's own
// polling is not counted, so a server nobody else uses has none.
const NO_REQUESTS = 'No API requests in the window (the Monitor\'s own polling is not counted)';
function Quiet() {
  return <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-4 tw:text-center tw:text-sm" data-testid="no-requests">{NO_REQUESTS}</div>;
}
// The busiest routes drawn on their own over time; the others add up as one.
const TOP_ROUTES = 5;
// A series over time: each point is its sample (`ts`) and slides to where the
// moving window puts it, at a steady pace that ends as the next one arrives.
// `isAnimationActive` stays 'auto', so reduced motion turns it off.
const STREAM = { animationDuration: STREAM_MS, animationEasing: 'linear', animationMatchBy: matchByDataKey('ts') } as const;
// The bars ease to their new lengths; a route keeps its bar as the order changes.
const EASE = { animationDuration: STREAM_MS, animationEasing: 'ease-in-out' } as const;

/** Polls the metrics every second for the new samples; keeps the data through a failure. */
function useMetrics() {
  const context = usePlaygroundContext();
  const token = authHeaders().Authorization || context?.cubejsToken || '';
  const [data, setData] = useState<MetricsSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const kept = useRef<MetricsSnapshot | null>(null);
  const busy = useRef(false);

  useEffect(() => {
    let live = true;
    kept.current = null;
    const load = async () => {
      // A slow answer is not asked for again on top of itself.
      if (busy.current) return;
      busy.current = true;
      try {
        const response = await apiFetch(metricsUrl(kept.current), { headers: token ? { Authorization: token } : {} });
        const body = await response.json().catch(() => null);
        if (!live) return;
        if (!response.ok) {
          setError(body?.error || `HTTP ${response.status}`);
          return;
        }
        kept.current = mergeSnapshot(kept.current, body);
        setData(kept.current);
        setError(null);
      } catch (e: any) {
        if (live) setError(e?.message || 'Could not read the metrics');
      } finally {
        busy.current = false;
      }
    };
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [token]);

  return { data, error };
}

function Kpi({
  label, value, hint, icon,
}: { label: string; value: string; hint?: string; icon?: ReactNode }) {
  return (
    <Card className="tw:gap-1 tw:py-4" data-testid="dashboard-kpi">
      <CardContent className="tw:relative tw:px-4">
        {icon ? (
          <span className="tw:absolute tw:right-3 tw:top-0 tw:flex tw:size-8 tw:items-center tw:justify-center tw:rounded-full tw:bg-primary/15 tw:text-primary tw:[&_svg]:size-4" aria-hidden="true">
            {icon}
          </span>
        ) : null}
        <div className="tw:text-xs tw:text-muted-foreground">{label}</div>
        <div className="tw:mt-1 tw:text-2xl tw:font-semibold tw:tabular-nums">{value}</div>
        {hint ? <div className="tw:text-xs tw:text-muted-foreground">{hint}</div> : null}
      </CardContent>
    </Card>
  );
}

/** `empty`, when given, is shown in place of the chart. */
function ChartCard({
  title, children, className, empty,
}: { title: string; children: ReactNode; className?: string; empty?: ReactNode }) {
  return (
    <Card className={cn('tw:gap-2 tw:py-4', className)} data-testid="dashboard-chart">
      <CardHeader className="tw:px-4">
        <CardTitle className="tw:text-sm tw:font-medium">{title}</CardTitle>
      </CardHeader>
      <CardContent className="tw:h-56 tw:px-2 tw:text-muted-foreground">
        {empty || <ResponsiveContainer width="100%" height="100%">{children as any}</ResponsiveContainer>}
      </CardContent>
    </Card>
  );
}

/** The window's time axis; what falls outside it (the padding samples) is clipped. */
function timeAxis(domain: [number, number], ticks: number[], minutes: WindowMinutes) {
  return (
    <XAxis
      dataKey="ts"
      type="number"
      scale="time"
      domain={domain}
      allowDataOverflow
      ticks={ticks}
      interval={0}
      tickFormatter={minutes === 1 ? secondLabel : minuteLabel}
      {...AXIS}
    />
  );
}

export function DashboardPage() {
  // The series stand out from the cards in either theme (3:1).
  const surface = useThemeColor('--pg-surface');
  const [BLUE, TEAL, AMBER, RED, VIOLET, SKY] = useMemo(
    () => [DASHBOARD_COLORS.blue, DASHBOARD_COLORS.teal, DASHBOARD_COLORS.amber, DASHBOARD_COLORS.red, DASHBOARD_COLORS.violet, DASHBOARD_COLORS.sky]
      .map((c) => readableColor(c, surface)),
    [surface]
  );
  const { data, error } = useMetrics();
  const [minutes, setMinutes] = useState<WindowMinutes>(WINDOWS[0]);

  const secs = data?.intervalSeconds || 5;
  const now = data?.samples.length ? data.samples[data.samples.length - 1].ts : Date.now();
  // The numbers read the window; the charts also draw a little past its edges.
  const inWindow = useMemo(() => (data ? windowSamples(data.samples, minutes, now) : []), [data, minutes, now]);
  const samples = useMemo(() => {
    if (!data) return [];
    return streamSamples(data.samples, minutes, now).map((s) => ({
      ...s,
      rssMb: s.rssBytes != null ? s.rssBytes / 1048576 : null,
    }));
  }, [data, minutes, now]);
  const domain = useMemo(() => streamDomain(minutes, now, secs), [minutes, now, secs]);
  const ticks = useMemo(() => streamTicks(domain, minutes), [domain, minutes]);
  const summary = useMemo(() => summarize(inWindow), [inWindow]);
  const byRoute = useMemo(() => requestsByRoute(inWindow), [inWindow]);
  const topRoutes = useMemo(() => byRoute.slice(0, TOP_ROUTES).map((r) => r.route), [byRoute]);
  const perRoute = useMemo(() => routeSeries(samples, topRoutes, secs), [samples, topRoutes, secs]);
  const cores = useMemo(() => coreUsage(inWindow), [inWindow]);
  const ROUTE_COLORS = [BLUE, TEAL, AMBER, VIOLET, SKY];
  const last = inWindow[inWindow.length - 1];

  return (
    <div className="pg-plain-buttons tw:text-foreground">
      <Header className="tw:flex tw:flex-wrap tw:items-center tw:justify-between tw:gap-3">
        <div>
          <h1 className="tw:text-3xl tw:font-semibold">Server Monitor</h1>
          <p className="tw:flex tw:items-center tw:gap-2 tw:text-sm tw:text-muted-foreground">
            <span className="tw:relative tw:flex tw:size-2" data-testid="live-dot" title={error ? 'Not receiving' : 'Live'}>
              {error ? null : <span className="tw:absolute tw:inline-flex tw:size-full tw:animate-ping tw:rounded-full tw:bg-primary tw:opacity-60" />}
              <span className={`tw:relative tw:inline-flex tw:size-2 tw:rounded-full ${error ? 'tw:bg-destructive' : 'tw:bg-primary'}`} />
            </span>
            {error ? 'Not receiving' : 'Live'} · server performance, every second
          </p>
        </div>
        <div role="group" aria-label="Time window" className="tw:inline-flex tw:rounded-md tw:border tw:border-border tw:p-0.5">
          {WINDOWS.map((w) => (
            <button
              key={w}
              type="button"
              aria-pressed={minutes === w}
              onClick={() => setMinutes(w)}
              className={cn(
                'tw:cursor-pointer tw:rounded tw:px-3 tw:py-1 tw:text-sm',
                minutes === w ? 'tw:bg-primary tw:text-primary-foreground tw:shadow-sm' : 'tw:text-muted-foreground tw:hover:bg-accent tw:hover:text-foreground'
              )}
            >
              {w === 60 ? '1 h' : `${w} min`}
            </button>
          ))}
        </div>
      </Header>
      <Content className="tw:pb-12">
        {error ? (
          <div
            role="alert"
            data-testid="dashboard-error"
            className="tw:mb-4 tw:rounded-md tw:border tw:border-destructive/40 tw:bg-destructive/10 tw:px-3 tw:py-2 tw:text-sm tw:text-destructive"
          >
            Could not read the metrics: {error}
          </div>
        ) : null}

        {!data && !error ? <EmptyState><Spinner className="tw:mx-auto" /></EmptyState> : null}

        {data ? (
          <>
            <div className="tw:grid tw:grid-cols-2 tw:gap-3 tw:md:grid-cols-3 tw:xl:grid-cols-6">
              <Kpi icon={<Activity />} label="Requests/s" value={formatNumber(summary.rps, 2)} hint={`${summary.requests} in the window`} />
              <Kpi icon={<Timer />} label="p95 latency (peak)" value={formatMs(summary.p95)} />
              <Kpi icon={<TriangleAlert />} label="5xx errors" value={formatPercent(summary.errorRate)} />
              <Kpi icon={<Cpu />} label="Server CPU" value={formatPercent(summary.procCpu)} hint={`host ${formatPercent(last?.hostCpu)}`} />
              <Kpi
                icon={<MemoryStick />}
                label="Server memory"
                value={formatBytes(summary.rssBytes)}
                hint={`host ${formatBytes(last?.memUsed)} of ${formatBytes(last?.memTotal)}`}
              />
              <Kpi icon={<Clock />} label="Uptime" value={formatUptime(data.uptimeSeconds)} hint={`${formatNumber(last?.inFlight)} in flight`} />
            </div>

            {inWindow.length === 0 ? (
              <EmptyState className="tw:mt-6">The first samples arrive in a few seconds</EmptyState>
            ) : (
              <div className="tw:mt-4 tw:grid tw:grid-cols-1 tw:gap-4 tw:lg:grid-cols-2">
                <ChartCard title="Requests per second, by status" className="tw:lg:col-span-2" empty={summary.requests === 0 ? <Quiet /> : null}>
                  <AreaChart
                    data={samples.map((s) => ({
                      ts: s.ts, '2xx': s.s2xx / secs, '3xx': s.s3xx / secs, '4xx': s.s4xx / secs, '5xx': s.s5xx / secs,
                    }))}
                  >
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={40} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => Number(v).toFixed(2)} />
                    <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                    <Area type="monotone" dataKey="2xx" stackId="s" stroke={TEAL} fill={TEAL} fillOpacity={0.35} {...STREAM} />
                    <Area type="monotone" dataKey="3xx" stackId="s" stroke={BLUE} fill={BLUE} fillOpacity={0.35} {...STREAM} />
                    <Area type="monotone" dataKey="4xx" stackId="s" stroke={AMBER} fill={AMBER} fillOpacity={0.35} {...STREAM} />
                    <Area type="monotone" dataKey="5xx" stackId="s" stroke={RED} fill={RED} fillOpacity={0.45} {...STREAM} />
                  </AreaChart>
                </ChartCard>

                <ChartCard title="Requests per second, by API (busiest 5)" empty={byRoute.length === 0 ? <Quiet /> : null}>
                  <AreaChart data={perRoute}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={40} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => Number(v).toFixed(2)} />
                    <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                    {topRoutes.map((route, i) => (
                      <Area
                        key={route}
                        type="monotone"
                        dataKey={route}
                        stackId="r"
                        stroke={ROUTE_COLORS[i]}
                        fill={ROUTE_COLORS[i]}
                        fillOpacity={0.35}
                        {...STREAM}
                      />
                    ))}
                    <Area type="monotone" dataKey={OTHER_ROUTES} stackId="r" stroke={RED} fill={RED} fillOpacity={0.25} {...STREAM} />
                  </AreaChart>
                </ChartCard>

                <ChartCard title="Requests by API in the window" empty={byRoute.length === 0 ? <Quiet /> : null}>
                  <BarChart data={byRoute.slice(0, 10)} layout="vertical" margin={{ left: 8, right: 16 }}>
                    <CartesianGrid {...GRID} vertical horizontal={false} />
                    <XAxis type="number" allowDecimals={false} {...AXIS} />
                    <YAxis type="category" dataKey="route" width={170} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} formatter={(v: any) => [formatNumber(Number(v)), 'Requests']} />
                    <Bar dataKey="count" fill={TEAL} radius={[0, 4, 4, 0]} {...EASE} animationMatchBy={matchByDataKey('route')} />
                  </BarChart>
                </ChartCard>

                <ChartCard title="Latency (p50, p95, p99)">
                  <LineChart data={samples}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={52} tickFormatter={(v) => formatMs(v)} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => formatMs(Number(v))} />
                    <Legend iconType="plainline" wrapperStyle={{ fontSize: 12 }} />
                    <Line type="monotone" dataKey="p50" stroke={TEAL} dot={false} strokeWidth={2} connectNulls {...STREAM} />
                    <Line type="monotone" dataKey="p95" stroke={BLUE} dot={false} strokeWidth={2} connectNulls {...STREAM} />
                    <Line
                      type="monotone"
                      dataKey="p99"
                      stroke={RED}
                      dot={false}
                      strokeWidth={1.5}
                      strokeDasharray="4 3"
                      connectNulls
                      {...STREAM}
                    />
                  </LineChart>
                </ChartCard>

                <ChartCard title="CPU (% of the host)">
                  <LineChart data={samples}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={40} domain={[0, 100]} tickFormatter={(v) => `${v}%`} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => formatPercent(Number(v))} />
                    <Legend iconType="plainline" wrapperStyle={{ fontSize: 12 }} />
                    <Line type="monotone" name="Server" dataKey="procCpu" stroke={BLUE} dot={false} strokeWidth={2} {...STREAM} />
                    <Line type="monotone" name="Host" dataKey="hostCpu" stroke={SKY} dot={false} strokeWidth={2} {...STREAM} />
                  </LineChart>
                </ChartCard>

                <ChartCard title="CPU by core (now and window average)" className="tw:lg:col-span-2">
                  {cores.length ? (
                    <BarChart data={cores} margin={{ right: 8 }}>
                      <CartesianGrid {...GRID} />
                      <XAxis dataKey="core" interval={0} {...AXIS} />
                      <YAxis width={40} domain={[0, 100]} tickFormatter={(v) => `${v}%`} {...AXIS} />
                      <Tooltip contentStyle={TOOLTIP_STYLE} formatter={(v: any) => formatPercent(Number(v))} />
                      <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                      <Bar name="Now" dataKey="now" fill={BLUE} radius={[4, 4, 0, 0]} {...EASE} />
                      <Bar name="Average" dataKey="avg" fill={SKY} fillOpacity={0.6} radius={[4, 4, 0, 0]} {...EASE} />
                    </BarChart>
                  ) : (
                    <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-sm">No per-core reading on this host</div>
                  )}
                </ChartCard>

                <ChartCard title="Network (all interfaces but loopback)">
                  <AreaChart data={samples}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={64} tickFormatter={(v) => formatRate(v)} {...AXIS} />
                    <Tooltip
                      contentStyle={TOOLTIP_STYLE}
                      labelFormatter={clockLabel}
                      formatter={(v: any, name: any, item: any) => {
                        const pps = name === 'Received' ? item.payload.netRxPps : item.payload.netTxPps;
                        return [`${formatRate(Number(v))} · ${formatNumber(pps, 0)} packets/s`, name];
                      }}
                    />
                    <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                    <Area type="monotone" name="Received" dataKey="netRxBps" stroke={TEAL} fill={TEAL} fillOpacity={0.3} {...STREAM} />
                    <Area type="monotone" name="Sent" dataKey="netTxBps" stroke={VIOLET} fill={VIOLET} fillOpacity={0.3} {...STREAM} />
                  </AreaChart>
                </ChartCard>

                <ChartCard title="Server memory (MB)">
                  <AreaChart data={samples}>
                    <defs>
                      <linearGradient id="dash-rss" x1="0" y1="0" x2="0" y2="1">
                        <stop offset="5%" stopColor={VIOLET} stopOpacity={0.5} />
                        <stop offset="95%" stopColor={VIOLET} stopOpacity={0.05} />
                      </linearGradient>
                    </defs>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={48} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => `${Number(v).toFixed(1)} MB`} />
                    <Area type="monotone" name="RSS" dataKey="rssMb" stroke={VIOLET} fill="url(#dash-rss)" {...STREAM} />
                  </AreaChart>
                </ChartCard>

                <ChartCard title="Host load average (1, 5, 15 min)">
                  <LineChart data={samples}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={40} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} formatter={(v: any) => Number(v).toFixed(2)} />
                    <Legend iconType="plainline" wrapperStyle={{ fontSize: 12 }} />
                    <Line type="monotone" name="1 min" dataKey="load1" stroke={BLUE} dot={false} strokeWidth={2} {...STREAM} />
                    <Line type="monotone" name="5 min" dataKey="load5" stroke={TEAL} dot={false} strokeWidth={2} {...STREAM} />
                    <Line type="monotone" name="15 min" dataKey="load15" stroke={AMBER} dot={false} strokeWidth={2} {...STREAM} />
                  </LineChart>
                </ChartCard>

                <ChartCard title="Slowest routes in the last hour (average)">
                  {data.routes.length ? (
                    <BarChart data={data.routes} layout="vertical" margin={{ left: 8, right: 16 }}>
                      <CartesianGrid {...GRID} vertical horizontal={false} />
                      <XAxis type="number" tickFormatter={(v) => formatMs(v)} {...AXIS} />
                      <YAxis type="category" dataKey="route" width={170} {...AXIS} />
                      <Tooltip
                        contentStyle={TOOLTIP_STYLE}
                        formatter={(v: any, _n: any, item: any) => [
                          `${formatMs(Number(v))} · max ${formatMs(item.payload.maxMs)} · ${item.payload.count} req · ${item.payload.errors} 5xx`,
                          'Average',
                        ]}
                      />
                      <Bar dataKey="avgMs" fill={BLUE} radius={[0, 4, 4, 0]} {...EASE} animationMatchBy={matchByDataKey('route')} />
                    </BarChart>
                  ) : (
                    <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-sm">No requests yet</div>
                  )}
                </ChartCard>

                <ChartCard title="Threads, open files and requests in flight">
                  <LineChart data={samples}>
                    <CartesianGrid {...GRID} />
                    {timeAxis(domain, ticks, minutes)}
                    <YAxis width={40} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} labelFormatter={clockLabel} />
                    <Legend iconType="plainline" wrapperStyle={{ fontSize: 12 }} />
                    <Line type="stepAfter" name="Threads" dataKey="threads" stroke={TEAL} dot={false} strokeWidth={2} {...STREAM} />
                    <Line type="stepAfter" name="Open files" dataKey="openFiles" stroke={VIOLET} dot={false} strokeWidth={2} {...STREAM} />
                    <Line type="stepAfter" name="In flight" dataKey="inFlight" stroke={AMBER} dot={false} strokeWidth={2} {...STREAM} />
                  </LineChart>
                </ChartCard>

                <ChartCard title="Host memory and disk">
                  <BarChart
                    layout="vertical"
                    margin={{ left: 8, right: 16 }}
                    data={[
                      { name: 'Memory', used: last?.memUsed ?? 0, free: Math.max(0, (last?.memTotal ?? 0) - (last?.memUsed ?? 0)) },
                      { name: 'Disk /', used: last?.diskUsed ?? 0, free: Math.max(0, (last?.diskTotal ?? 0) - (last?.diskUsed ?? 0)) },
                    ]}
                  >
                    <XAxis type="number" tickFormatter={(v) => formatBytes(v)} {...AXIS} />
                    <YAxis type="category" dataKey="name" width={70} {...AXIS} />
                    <Tooltip contentStyle={TOOLTIP_STYLE} formatter={(v: any) => formatBytes(Number(v))} />
                    <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} />
                    <Bar name="Used" dataKey="used" stackId="m" fill={BLUE} {...EASE} />
                    <Bar name="Free" dataKey="free" stackId="m" fill={SKY} fillOpacity={0.5} radius={[0, 4, 4, 0]} {...EASE} />
                  </BarChart>
                </ChartCard>
              </div>
            )}
          </>
        ) : null}
      </Content>
    </div>
  );
}
