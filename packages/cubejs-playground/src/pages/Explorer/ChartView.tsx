import { useEffect, useMemo, useState } from 'react';
import {
  Area, AreaChart, Bar, BarChart, CartesianGrid, Cell, ComposedChart, Funnel, FunnelChart, LabelList, Legend, Line,
  LineChart, Pie, PieChart, PolarAngleAxis, PolarGrid, PolarRadiusAxis, Radar, RadarChart, RadialBar, RadialBarChart,
  ResponsiveContainer, Scatter, ScatterChart, SunburstChart, Tooltip, Treemap, XAxis, YAxis, ZAxis,
} from 'recharts';

import { Spinner } from '@/components/kit';

import { onUnauthorized } from '../../shared/auth';
import { DASHBOARD_PALETTES } from '../../QueryBuilderV2/utils/chart-colors';
import { formatValue, loadRows, Row } from '../Schema/preview';
import {
  ChartSpec, chartFields, dataHeaders, MemberKind, rowKey, toCubeQuery,
} from './dashboards';
import { CubeMeta, findMember } from './meta';
import {
  cartesian, compact, hierarchy, label, Lookup, pairs, points, slices, total, waterfall,
} from './shape';
import { VISUAL_BY_ID } from './visuals';

const AXIS = { stroke: 'currentColor', fontSize: 11, tickLine: false, axisLine: false } as const;
const TOOLTIP_STYLE = {
  background: 'var(--popover, #fff)',
  color: 'var(--popover-foreground, #111)',
  border: '1px solid var(--border, #ddd)',
  borderRadius: 8,
  fontSize: 12,
};
// Text drawn on a colored tile or slice.
const ON_COLOR = 'var(--primary-foreground, #fff)';

const doFetch = (url: string, init: RequestInit) => fetch(url, init).then((r) => {
  onUnauthorized(r);
  return r;
});

/** How the chart's fields read: kind, title and type, from the data model. */
export function lookup(cubes: CubeMeta[] | null): Lookup {
  const kindOf = (field: string): MemberKind | undefined => {
    for (const c of cubes ?? []) {
      if (c.measures.some((m) => m.name === field)) return 'measure';
      if (c.timeDimensions.some((m) => m.name === field)) return 'time';
      if (c.dimensions.some((m) => m.name === field)) return 'dimension';
    }
    return undefined;
  };
  return {
    kind: kindOf,
    title: (field) => findMember(cubes, field)?.title ?? field.split('.').pop() ?? field,
    type: (field) => findMember(cubes, field)?.type,
  };
}

/** The chart's rows, reloaded whenever its query changes. */
export function useChartRows(basePath: string, workspaceId: string, chart: ChartSpec, cubes: CubeMeta[] | null) {
  const look = useMemo(() => lookup(cubes), [cubes]);
  // Until the model arrives a field's kind is unknown: ask nothing yet.
  const query = useMemo(() => (cubes ? toCubeQuery(chart, look.kind) : null), [chart.visual, chart.wells, chart.time, cubes]);
  const key = JSON.stringify(query);
  const [state, setState] = useState<{ rows: Row[] | null; error: string | null; loading: boolean }>({
    rows: null, error: null, loading: false,
  });

  useEffect(() => {
    if (!query) {
      setState({ rows: null, error: null, loading: false });
      return undefined;
    }
    let live = true;
    setState((s) => ({ ...s, loading: true, error: null }));
    loadRows(`${basePath.replace(/\/$/, '')}/v1/load`, dataHeaders(workspaceId), query, doFetch).then(
      (rows) => live && setState({ rows, error: null, loading: false }),
      (e) => live && setState({ rows: null, error: e?.message || 'The query failed', loading: false })
    );
    return () => {
      live = false;
    };
  }, [basePath, workspaceId, key]);

  return { query, look, ...state };
}

function legendProps(position: ChartSpec['format']['legend']) {
  if (position === 'right') return { layout: 'vertical' as const, align: 'right' as const, verticalAlign: 'middle' as const };
  return { verticalAlign: position === 'top' ? ('top' as const) : ('bottom' as const) };
}

function Responsive({ children }: { children: any }) {
  return <ResponsiveContainer width="100%" height="100%">{children}</ResponsiveContainer>;
}

/** A treemap tile: its color, and its name and value when it has room. */
function TreemapCell(props: any) {
  const { x, y, width, height, name, value, depth, index, colors, labels } = props;
  if (!(width > 0 && height > 0) || depth === 0) return null;
  const fill = props.fill ?? colors[index % colors.length];
  return (
    <g>
      <rect x={x} y={y} width={width} height={height} rx={4} fill={fill} fillOpacity={depth === 1 ? 1 : 0.85} stroke="var(--card, #fff)" strokeWidth={2} />
      {width > 60 && height > 28 ? (
        <>
          <text x={x + 8} y={y + 18} fill={ON_COLOR} fontSize={11} fontWeight={600}>{String(name).slice(0, Math.floor(width / 7))}</text>
          {labels ? <text x={x + 8} y={y + 32} fill={ON_COLOR} fillOpacity={0.85} fontSize={10}>{compact(value)}</text> : null}
        </>
      ) : null}
    </g>
  );
}

type Props = { chart: ChartSpec; rows: Row[]; look: Lookup };

/** Draws rows that already arrived, as the chart's visual. */
export function ChartBody({ chart, rows, look }: Props) {
  const { format, visual } = chart;
  const palette: readonly string[] = DASHBOARD_PALETTES[format.palette] ?? DASHBOARD_PALETTES.bossa;
  const color = (i: number) => palette[i % palette.length];
  const anim = {
    isAnimationActive: format.animate,
    animationDuration: 900,
    animationEasing: 'ease-out' as const,
  };
  const curve = format.smooth ? 'monotone' : 'linear';
  const legend = format.legend !== 'none'
    ? <Legend iconType="circle" iconSize={8} wrapperStyle={{ fontSize: 11, paddingTop: 4 }} {...legendProps(format.legend)} />
    : null;
  const tooltip = <Tooltip contentStyle={TOOLTIP_STYLE} cursor={{ fill: 'currentColor', fillOpacity: 0.06 }} />;
  const grid = format.grid ? <CartesianGrid stroke="currentColor" strokeOpacity={0.1} vertical={false} /> : null;

  if (visual === 'card') {
    const field = chart.wells.values?.[0];
    const value = total(rows, field);
    let text = '—';
    if (value != null) text = Math.abs(value) >= 100000 ? compact(value) : formatValue(String(Math.round(value * 100) / 100), 'number') ?? '—';
    return (
      <div className="dashboard-pop tw:flex tw:h-full tw:flex-col tw:items-center tw:justify-center" data-testid="chart-kpi">
        <div className="tw:text-4xl tw:font-semibold tw:tabular-nums tw:text-foreground" title={value == null ? '' : String(value)}>{text}</div>
        {field ? <div className="tw:mt-1 tw:text-xs">{look.title(field)}</div> : null}
      </div>
    );
  }

  if (visual === 'table') {
    const columns = chart.wells.columns ?? [];
    const right = (c: string) => (look.kind(c) === 'measure' ? 'tw:text-right tw:tabular-nums' : 'tw:text-left');
    return (
      <div className="tw:h-full tw:overflow-auto">
        <table className="tw:w-full tw:border-collapse tw:text-xs tw:text-foreground" data-testid="chart-table">
          <thead className="tw:sticky tw:top-0 tw:z-[1] tw:bg-muted">
            <tr>
              {columns.map((c) => (
                <th key={c} className={`tw:border-b tw:border-border tw:px-2 tw:py-1.5 tw:font-semibold ${right(c)}`}>{look.title(c)}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              // eslint-disable-next-line react/no-array-index-key
              <tr key={i} className="tw:even:bg-muted/40 tw:hover:bg-accent/60">
                {columns.map((c) => (
                  <td key={c} className={`tw:border-b tw:border-border/40 tw:px-2 tw:py-1 ${right(c)}`}>
                    {label(r[rowKey(c, look.kind(c), chart)], c, look)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  if (visual === 'pie' || visual === 'donut') {
    const data = slices(rows, chart, look);
    const donut = visual === 'donut';
    return (
      <Responsive>
        <PieChart>
          {tooltip}
          {legend}
          <Pie
            data={data}
            dataKey="value"
            nameKey="name"
            innerRadius={donut ? '55%' : 0}
            outerRadius="80%"
            paddingAngle={donut ? 2 : 0}
            cornerRadius={donut ? 4 : 0}
            label={format.labels ? ({ percent }: any) => `${Math.round((percent ?? 0) * 100)}%` : false}
            {...anim}
          >
            {data.map((d, i) => <Cell key={d.name} fill={color(i)} stroke="var(--card, #fff)" />)}
          </Pie>
        </PieChart>
      </Responsive>
    );
  }

  if (visual === 'gauge') {
    const field = chart.wells.values?.[0];
    const value = total(rows, field) ?? 0;
    const target = chart.wells.values2?.[0];
    const max = (target ? total(rows, target) : null) ?? format.gaugeMax ?? (value > 0 ? value * 1.25 : 100);
    const share = max > 0 ? Math.min(Math.max(value / max, 0), 1) : 0;
    return (
      <div className="tw:relative tw:h-full" data-testid="chart-gauge">
        <Responsive>
          <PieChart>
            <Pie
              data={[{ name: 'value', value: share }, { name: 'rest', value: 1 - share }]}
              dataKey="value"
              startAngle={200}
              endAngle={-20}
              innerRadius="62%"
              outerRadius="88%"
              cornerRadius={6}
              stroke="none"
              {...anim}
            >
              <Cell fill={color(0)} />
              <Cell fill="currentColor" fillOpacity={0.12} />
            </Pie>
          </PieChart>
        </Responsive>
        <div className="tw:pointer-events-none tw:absolute tw:inset-0 tw:flex tw:flex-col tw:items-center tw:justify-center">
          <div className="tw:text-2xl tw:font-semibold tw:tabular-nums tw:text-foreground">{compact(value)}</div>
          <div className="tw:text-[11px]">{`of ${compact(max)} · ${Math.round(share * 100)}%`}</div>
        </div>
      </div>
    );
  }

  if (visual === 'radialBar') {
    const data = slices(rows, chart, look, 8).map((d, i) => ({ ...d, fill: color(i) }));
    return (
      <Responsive>
        <RadialBarChart data={data} innerRadius="18%" outerRadius="95%" startAngle={90} endAngle={-270} barSize={10}>
          {tooltip}
          {legend}
          <RadialBar
            dataKey="value"
            background={{ fill: 'currentColor', fillOpacity: 0.06 }}
            cornerRadius={6}
            label={format.labels ? { position: 'insideStart', fill: ON_COLOR, fontSize: 10 } : false}
            {...anim}
          />
        </RadialBarChart>
      </Responsive>
    );
  }

  if (visual === 'funnel') {
    const data = slices(rows, chart, look).map((d, i) => ({ ...d, fill: color(i) }));
    return (
      <Responsive>
        <FunnelChart>
          {tooltip}
          <Funnel dataKey="value" nameKey="name" data={data} {...anim}>
            <LabelList position="right" dataKey="name" fill="currentColor" stroke="none" fontSize={11} />
            {format.labels ? <LabelList position="center" dataKey="value" fill={ON_COLOR} stroke="none" fontSize={11} formatter={compact} /> : null}
          </Funnel>
        </FunnelChart>
      </Responsive>
    );
  }

  if (visual === 'treemap') {
    const data = hierarchy(rows, chart, look).map((g, i) => ({
      ...g,
      fill: color(i),
      children: (g as any).children?.map((c: any) => ({ ...c, fill: color(i) })),
    }));
    return (
      <Responsive>
        <Treemap
          data={data}
          dataKey="value"
          nameKey="name"
          aspectRatio={4 / 3}
          content={<TreemapCell colors={palette} labels={format.labels} />}
          {...anim}
        >
          {tooltip}
        </Treemap>
      </Responsive>
    );
  }

  if (visual === 'sunburst') {
    const children = hierarchy(rows, chart, look).map((g, i) => ({
      ...g,
      fill: color(i),
      children: (g as any).children?.map((c: any) => ({ ...c, fill: color(i) })),
    }));
    return (
      <Responsive>
        <SunburstChart data={{ name: 'Total', children }} dataKey="value" nameKey="name" innerRadius={24} stroke="var(--card, #fff)">
          {tooltip}
        </SunburstChart>
      </Responsive>
    );
  }

  if (visual === 'radar') {
    const { data, series } = cartesian(rows, chart, look);
    return (
      <Responsive>
        <RadarChart data={data} outerRadius="72%">
          <PolarGrid stroke="currentColor" strokeOpacity={0.15} />
          <PolarAngleAxis dataKey="__x" tick={{ fontSize: 10, fill: 'currentColor' }} />
          <PolarRadiusAxis tick={false} axisLine={false} />
          {tooltip}
          {legend}
          {series.map((s, i) => (
            <Radar key={s.key} name={s.name} dataKey={s.key} stroke={color(i)} fill={color(i)} fillOpacity={0.25} {...anim} />
          ))}
        </RadarChart>
      </Responsive>
    );
  }

  if (visual === 'scatter' || visual === 'bubble') {
    const groups = points(rows, chart, look);
    const x = chart.wells.values?.[0];
    const y = chart.wells.values2?.[0];
    return (
      <Responsive>
        <ScatterChart margin={{ top: 8, right: 12, bottom: 4, left: 0 }}>
          {grid}
          <XAxis type="number" dataKey="x" name={x ? look.title(x) : 'x'} tickFormatter={compact} {...AXIS} />
          <YAxis type="number" dataKey="y" name={y ? look.title(y) : 'y'} tickFormatter={compact} width={44} {...AXIS} />
          <ZAxis type="number" dataKey="z" range={visual === 'bubble' ? [40, 900] : [50, 50]} />
          <Tooltip contentStyle={TOOLTIP_STYLE} cursor={{ strokeDasharray: '3 3' }} />
          {legend}
          {groups.map((g, i) => (
            <Scatter key={g.name} name={g.name} data={g.data} fill={color(i)} fillOpacity={visual === 'bubble' ? 0.6 : 0.85} {...anim} />
          ))}
        </ScatterChart>
      </Responsive>
    );
  }

  if (visual === 'waterfall') {
    const data = waterfall(rows, chart, look);
    return (
      <Responsive>
        <BarChart data={data} margin={{ top: 12, right: 8, left: 0, bottom: 0 }}>
          {grid}
          <XAxis dataKey="__x" minTickGap={16} {...AXIS} />
          <YAxis tickFormatter={compact} width={44} {...AXIS} />
          <Tooltip contentStyle={TOOLTIP_STYLE} formatter={(_v: any, _n: any, item: any) => [compact(item.payload.value), 'Value']} />
          <Bar dataKey="range" radius={[3, 3, 3, 3]} {...anim}>
            {data.map((d) => {
              let fill = color(1);
              if ((d as any).total) fill = color(0);
              else if (!d.up) fill = color(5);
              return <Cell key={d.__x} fill={fill} />;
            })}
            {format.labels ? <LabelList dataKey="value" position="top" fontSize={10} fill="currentColor" formatter={compact} /> : null}
          </Bar>
        </BarChart>
      </Responsive>
    );
  }

  if (visual === 'pyramid') {
    const data = pairs(rows, chart, look).map((d) => ({ ...d, a: -Math.abs(d.a) }));
    const [a, b] = [chart.wells.values?.[0], chart.wells.values2?.[0]];
    return (
      <Responsive>
        <BarChart data={data} layout="vertical" stackOffset="sign" barCategoryGap={2}>
          {grid}
          <XAxis type="number" tickFormatter={(v) => compact(Math.abs(v))} {...AXIS} />
          <YAxis type="category" dataKey="__x" width={80} {...AXIS} />
          <Tooltip contentStyle={TOOLTIP_STYLE} formatter={(v: any) => compact(Math.abs(Number(v)))} />
          {legend}
          <Bar dataKey="a" name={a ? look.title(a) : 'Left'} stackId="p" fill={color(0)} radius={[3, 0, 0, 3]} {...anim} />
          <Bar dataKey="b" name={b ? look.title(b) : 'Right'} stackId="p" fill={color(1)} radius={[0, 3, 3, 0]} {...anim} />
        </BarChart>
      </Responsive>
    );
  }

  if (visual === 'rangeArea') {
    const data = pairs(rows, chart, look).map((d) => ({ ...d, range: [Math.min(d.a, d.b), Math.max(d.a, d.b)] }));
    return (
      <Responsive>
        <AreaChart data={data} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          {grid}
          <XAxis dataKey="__x" minTickGap={24} {...AXIS} />
          <YAxis tickFormatter={compact} width={44} {...AXIS} />
          {tooltip}
          <Area type={curve} dataKey="range" name="Range" stroke={color(0)} fill={color(0)} fillOpacity={0.3} {...anim} />
        </AreaChart>
      </Responsive>
    );
  }

  if (visual === 'combo') {
    const columns = cartesian(rows, chart, look, 'values');
    const lines = cartesian(rows, { ...chart, wells: { ...chart.wells, legend: [] } }, look, 'values2');
    const byX = new Map(lines.data.map((p) => [p.__x, p]));
    const data = columns.data.map((p) => {
      const l = byX.get(p.__x) ?? {};
      const merged: Record<string, any> = { ...p };
      lines.series.forEach((s) => {
        merged[`l_${s.key}`] = l[s.key];
      });
      return merged;
    });
    return (
      <Responsive>
        <ComposedChart data={data} margin={{ top: 8, right: 8, left: 0, bottom: 0 }}>
          {grid}
          <XAxis dataKey="__x" minTickGap={24} {...AXIS} />
          <YAxis yAxisId="l" tickFormatter={compact} width={44} {...AXIS} />
          {lines.series.length ? <YAxis yAxisId="r" orientation="right" tickFormatter={compact} width={44} {...AXIS} /> : null}
          {tooltip}
          {legend}
          {columns.series.map((s, i) => (
            <Bar key={s.key} yAxisId="l" dataKey={s.key} name={s.name} fill={color(i)} radius={[4, 4, 0, 0]} {...anim} />
          ))}
          {lines.series.map((s, i) => (
            <Line
              key={s.key}
              yAxisId="r"
              type={curve}
              dataKey={`l_${s.key}`}
              name={s.name}
              stroke={color(columns.series.length + i)}
              strokeWidth={2.5}
              dot={{ r: 3 }}
              {...anim}
            />
          ))}
        </ComposedChart>
      </Responsive>
    );
  }

  // Columns, bars, lines and areas, stacked or not.
  const { data, series } = cartesian(rows, chart, look);
  const horizontal = ['bar', 'stackedBar', 'percentBar'].includes(visual);
  const stacked = ['stackedColumn', 'stackedBar', 'stackedArea', 'percentColumn', 'percentBar', 'percentArea'].includes(visual);
  const percent = visual.startsWith('percent');
  const stackId = stacked ? 'stack' : undefined;
  const labels = (i: number) => (format.labels && (!stacked || i === series.length - 1)
    ? <LabelList dataKey={series[i].key} position={horizontal ? 'right' : 'top'} fontSize={10} fill="currentColor" formatter={compact} />
    : null);
  const valueAxis = { tickFormatter: percent ? (v: number) => `${Math.round(v * 100)}%` : compact, ...AXIS };
  const axes = horizontal ? (
    <>
      <XAxis type="number" {...valueAxis} />
      <YAxis type="category" dataKey="__x" width={90} {...AXIS} />
    </>
  ) : (
    <>
      <XAxis dataKey="__x" minTickGap={24} {...AXIS} />
      <YAxis width={44} {...valueAxis} />
    </>
  );
  const common = { data, margin: { top: 12, right: 12, left: 0, bottom: 0 }, stackOffset: percent ? ('expand' as const) : undefined };

  if (visual === 'line') {
    return (
      <Responsive>
        <LineChart {...common}>
          {grid}
          {axes}
          {tooltip}
          {legend}
          {series.map((s, i) => (
            <Line key={s.key} type={curve} dataKey={s.key} name={s.name} stroke={color(i)} strokeWidth={2.5} dot={false} activeDot={{ r: 5 }} {...anim}>
              {labels(i)}
            </Line>
          ))}
        </LineChart>
      </Responsive>
    );
  }
  if (visual === 'area' || visual === 'stackedArea' || visual === 'percentArea') {
    return (
      <Responsive>
        <AreaChart {...common}>
          <defs>
            {series.map((s, i) => (
              <linearGradient key={s.key} id={`grad-${chart.id}-${s.key}`} x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor={color(i)} stopOpacity={0.55} />
                <stop offset="95%" stopColor={color(i)} stopOpacity={0.05} />
              </linearGradient>
            ))}
          </defs>
          {grid}
          {axes}
          {tooltip}
          {legend}
          {series.map((s, i) => (
            <Area
              key={s.key}
              type={curve}
              dataKey={s.key}
              name={s.name}
              stackId={stackId}
              stroke={color(i)}
              strokeWidth={2}
              fill={`url(#grad-${chart.id}-${s.key})`}
              {...anim}
            >
              {labels(i)}
            </Area>
          ))}
        </AreaChart>
      </Responsive>
    );
  }
  return (
    <Responsive>
      <BarChart {...common} layout={horizontal ? 'vertical' : 'horizontal'} barCategoryGap="18%">
        {grid}
        {axes}
        {tooltip}
        {legend}
        {series.map((s, i) => {
          const last = !stacked || i === series.length - 1;
          const r = last ? 4 : 0;
          const radius: [number, number, number, number] = horizontal ? [0, r, r, 0] : [r, r, 0, 0];
          return (
            <Bar key={s.key} dataKey={s.key} name={s.name} stackId={stackId} fill={color(i)} radius={radius} {...anim}>
              {labels(i)}
            </Bar>
          );
        })}
      </BarChart>
    </Responsive>
  );
}

/** A chart with its data: loading, its error, a hint while it asks nothing. */
export function ChartView({
  basePath, workspaceId, chart, cubes,
}: { basePath: string; workspaceId: string; chart: ChartSpec; cubes: CubeMeta[] | null }) {
  const {
    query, rows, error, loading, look,
  } = useChartRows(basePath, workspaceId, chart, cubes);
  const spec = VISUAL_BY_ID[chart.visual];

  if (!query) {
    const missing = spec.wells.filter((w) => w.required && !(chart.wells[w.id] ?? []).length).map((w) => w.label);
    return (
      <div className="tw:flex tw:h-full tw:flex-col tw:items-center tw:justify-center tw:gap-2 tw:px-4 tw:text-center tw:text-xs" data-testid="chart-hint">
        <span className="tw:text-muted-foreground/50 tw:[&_svg]:size-9">{spec.icon}</span>
        {chart.cube || chartFields(chart).length
          ? `Add fields to ${missing.join(', ') || 'the wells'}.`
          : 'Pick a cube and drag fields from the Data pane.'}
      </div>
    );
  }
  if (error) {
    return (
      <div role="alert" className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-4 tw:text-center tw:text-xs tw:text-destructive" data-testid="chart-error">
        {error}
      </div>
    );
  }
  if (!rows) {
    return <div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner /></div>;
  }
  return (
    <div className="tw:relative tw:h-full">
      {loading ? <div className="tw:absolute tw:right-1 tw:top-1 tw:z-[2]"><Spinner /></div> : null}
      {rows.length ? <ChartBody chart={chart} rows={rows} look={look} /> : (
        <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-xs">No data</div>
      )}
    </div>
  );
}
