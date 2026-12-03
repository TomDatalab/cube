import { useEffect, useMemo, useState } from 'react';
import {
  Area, AreaChart, Bar, BarChart, CartesianGrid, Cell, Legend, Line, LineChart, Pie, PieChart,
  ResponsiveContainer, Tooltip, XAxis, YAxis,
} from 'recharts';

import { Spinner } from '@/components/kit';

import { onUnauthorized } from '../../shared/auth';
import { getChartColorByIndex } from '../../QueryBuilderV2/utils/chart-colors';
import { formatValue, loadRows, Row } from '../Schema/preview';
import { ChartSpec, dataHeaders, PIE_SLICES, toCubeQuery } from './dashboards';
import { CubeMeta, findMember } from './meta';

const AXIS = { stroke: 'currentColor', fontSize: 11, tickLine: false, axisLine: false } as const;
const GRID = { stroke: 'currentColor', strokeOpacity: 0.12, vertical: false } as const;
const TOOLTIP_STYLE = {
  background: 'var(--popover, #fff)',
  color: 'var(--popover-foreground, #111)',
  border: '1px solid var(--border, #ddd)',
  borderRadius: 8,
  fontSize: 12,
};

const doFetch = (url: string, init: RequestInit) => fetch(url, init).then((r) => {
  onUnauthorized(r);
  return r;
});

/** The chart's rows, reloaded whenever its query changes. */
export function useChartRows(basePath: string, workspaceId: string, chart: ChartSpec) {
  const query = useMemo(() => toCubeQuery(chart.query), [chart.query]);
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

  return { query, ...state };
}

const num = (v: unknown) => {
  const n = typeof v === 'number' ? v : Number(v);
  return Number.isFinite(n) ? n : null;
};

/** The key of the chart's x axis in the rows: the time dimension, else the first dimension. */
export function axisKey(chart: ChartSpec): string | null {
  const t = chart.query.timeDimension;
  if (t?.granularity) return `${t.dimension}.${t.granularity}`;
  return chart.query.dimensions[0] ?? null;
}

type Props = {
  chart: ChartSpec;
  rows: Row[];
  cubes: CubeMeta[] | null;
};

/** Draws rows that already arrived. */
export function ChartBody({ chart, rows, cubes }: Props) {
  const { measures, dimensions, timeDimension } = chart.query;
  const title = (name: string) => findMember(cubes, name)?.title ?? name;
  const typeOf = (name: string) => findMember(cubes, name)?.type;
  const x = axisKey(chart);
  const xIsTime = Boolean(timeDimension?.granularity);
  const label = (v: unknown) => (xIsTime ? formatValue(v, 'time') ?? '' : String(v ?? '∅'));

  if (chart.type === 'kpi') {
    const m = measures[0];
    const total = m ? rows.reduce((sum, r) => sum + (num(r[m]) ?? 0), 0) : null;
    return (
      <div className="tw:flex tw:h-full tw:flex-col tw:items-center tw:justify-center" data-testid="chart-kpi">
        <div className="tw:text-4xl tw:font-semibold tw:tabular-nums tw:text-foreground">
          {total == null ? '—' : formatValue(String(Math.round(total * 100) / 100), 'number')}
        </div>
        {m ? <div className="tw:mt-1 tw:text-xs">{title(m)}</div> : null}
      </div>
    );
  }

  if (chart.type === 'table') {
    const columns = [...(x && xIsTime ? [x] : []), ...dimensions, ...measures];
    return (
      <div className="tw:h-full tw:overflow-auto">
        <table className="tw:w-full tw:text-xs tw:text-foreground" data-testid="chart-table">
          <thead className="tw:sticky tw:top-0 tw:bg-card">
            <tr>
              {columns.map((c) => (
                <th key={c} className="tw:border-b tw:border-border tw:px-2 tw:py-1 tw:text-left tw:font-medium">
                  {c === x && xIsTime ? title(timeDimension!.dimension) : title(c)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              // eslint-disable-next-line react/no-array-index-key
              <tr key={i}>
                {columns.map((c) => (
                  <td key={c} className="tw:border-b tw:border-border/50 tw:px-2 tw:py-1">
                    {formatValue(r[c], c === x && xIsTime ? 'time' : typeOf(c)) ?? '∅'}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  const data = rows.map((r) => {
    const point: Record<string, unknown> = { __x: x ? label(r[x]) : '' };
    measures.forEach((m) => {
      point[m] = num(r[m]);
    });
    return point;
  });

  if (chart.type === 'pie') {
    const m = measures[0];
    const slices = data.filter((d) => m && d[m] != null).slice(0, PIE_SLICES);
    return (
      <ResponsiveContainer width="100%" height="100%">
        <PieChart>
          <Tooltip contentStyle={TOOLTIP_STYLE} />
          {chart.options.legend ? <Legend wrapperStyle={{ fontSize: 12 }} /> : null}
          {m ? (
            <Pie data={slices} dataKey={m} nameKey="__x" innerRadius="45%" outerRadius="80%" isAnimationActive={false}>
              {slices.map((s, i) => <Cell key={String(s.__x)} fill={getChartColorByIndex(i)} />)}
            </Pie>
          ) : null}
        </PieChart>
      </ResponsiveContainer>
    );
  }

  const series = measures.map((m, i) => ({ key: m, name: title(m), color: getChartColorByIndex(i) }));
  const stack = chart.options.stacked ? 's' : undefined;
  const common = (
    <>
      <CartesianGrid {...GRID} />
      <XAxis dataKey="__x" minTickGap={24} {...AXIS} />
      <YAxis width={48} {...AXIS} />
      <Tooltip contentStyle={TOOLTIP_STYLE} />
      {chart.options.legend ? <Legend iconType="circle" wrapperStyle={{ fontSize: 12 }} /> : null}
    </>
  );

  return (
    <ResponsiveContainer width="100%" height="100%">
      {chart.type === 'bar' ? (
        <BarChart data={data}>
          {common}
          {series.map((s) => <Bar key={s.key} dataKey={s.key} name={s.name} fill={s.color} stackId={stack} isAnimationActive={false} />)}
        </BarChart>
      ) : chart.type === 'line' ? (
        <LineChart data={data}>
          {common}
          {series.map((s) => (
            <Line key={s.key} type="monotone" dataKey={s.key} name={s.name} stroke={s.color} dot={false} strokeWidth={2} isAnimationActive={false} />
          ))}
        </LineChart>
      ) : (
        <AreaChart data={data}>
          {common}
          {series.map((s) => (
            <Area
              key={s.key}
              type="monotone"
              dataKey={s.key}
              name={s.name}
              stroke={s.color}
              fill={s.color}
              fillOpacity={0.3}
              stackId={stack}
              isAnimationActive={false}
            />
          ))}
        </AreaChart>
      )}
    </ResponsiveContainer>
  );
}

/** A chart with its data: loading, its error, a hint while it asks nothing. */
export function ChartView({ basePath, workspaceId, chart, cubes }: { basePath: string; workspaceId: string; chart: ChartSpec; cubes: CubeMeta[] | null }) {
  const { query, rows, error, loading } = useChartRows(basePath, workspaceId, chart);

  if (!query) {
    return (
      <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-4 tw:text-center tw:text-xs" data-testid="chart-hint">
        Pick a cube and add a measure or a dimension in the tabs.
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
      {loading ? <div className="tw:absolute tw:right-1 tw:top-1"><Spinner /></div> : null}
      {rows.length ? <ChartBody chart={chart} rows={rows} cubes={cubes} /> : (
        <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-xs">No data</div>
      )}
    </div>
  );
}
