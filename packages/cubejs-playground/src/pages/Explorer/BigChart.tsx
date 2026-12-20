// The big data visuals: uPlot draws hundreds of thousands of points on a canvas, where the SVG
// charts (recharts) slow down past a few thousand. Drag on it to zoom in on X, double click to
// zoom back out; the legend shows the values under the cursor.

import { useEffect, useMemo, useRef } from 'react';
import uPlot from 'uplot';
import 'uplot/dist/uPlot.min.css';

import { DASHBOARD_PALETTES, readablePalette } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { Row } from '../Schema/preview';
import { bigColumns, BigColumns } from './bigData';
import { BIG_QUERY_LIMIT, ChartSpec } from './dashboards';
import { compact, Lookup } from './shape';

type Props = { chart: ChartSpec; rows: Row[]; look: Lookup };

const MIN = { width: 240, height: 160 };

// A hex color, see-through, to fill under a line.
const faint = (color: string) => (/^#[0-9a-f]{6}$/i.test(color) ? `${color}40` : color);

function seriesFor(visual: ChartSpec['visual'], color: string): uPlot.Series {
  const base = { stroke: color, width: 1.25, spanGaps: false } as uPlot.Series;
  if (visual === 'bigArea') return { ...base, fill: faint(color) };
  if (visual === 'bigScatter') {
    return {
      ...base, paths: () => null, points: { show: true, size: 3, width: 0, fill: color, stroke: color },
    };
  }
  if (visual === 'bigColumn') {
    return {
      ...base, fill: faint(color), paths: uPlot.paths.bars!({ size: [0.6, 100] }), points: { show: false },
    };
  }
  return { ...base, points: { show: false } };
}

function options(cols: BigColumns, visual: ChartSpec['visual'], palette: readonly string[], text: string, line: string, size: { width: number; height: number }): uPlot.Options {
  const axis = { stroke: text, grid: { stroke: line, width: 1 }, ticks: { stroke: line, width: 1 }, font: '11px system-ui, sans-serif' };
  const xValues = cols.x === 'category'
    ? (_: uPlot, splits: number[]) => splits.map((v) => (Number.isInteger(v) ? cols.categories[v] ?? '' : ''))
    : cols.x === 'number' ? (_: uPlot, splits: number[]) => splits.map((v) => compact(v)) : undefined;
  return {
    ...size,
    // Times are shown as they come (UTC).
    tzDate: (ts: number) => uPlot.tzDate(new Date(ts * 1000), 'Etc/UTC'),
    scales: { x: { time: cols.x === 'time' } },
    cursor: { drag: { x: true, y: false, setScale: true } },
    legend: { show: true, live: true },
    axes: [
      { ...axis, ...(xValues ? { values: xValues } : {}) },
      { ...axis, values: (_: uPlot, splits: number[]) => splits.map((v) => compact(v)), size: 56 },
    ],
    series: [
      { label: cols.xLabel },
      ...cols.series.map((s, i) => ({ ...seriesFor(visual, palette[i % palette.length]), label: s.label })),
    ],
  };
}

export default function BigChart({ chart, rows, look }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const surface = useThemeColor('--pg-surface');
  const text = useThemeColor('--pg-muted');
  const line = useThemeColor('--pg-hairline');
  const palette = useMemo(
    () => readablePalette(DASHBOARD_PALETTES[chart.format.palette] ?? DASHBOARD_PALETTES.bossa, surface),
    [chart.format.palette, surface],
  );
  const cols = useMemo(() => bigColumns(rows, chart, look), [rows, chart.wells, chart.time, look]);
  const points = cols.data[0].length;

  // A new chart for new data, a new visual or a new theme; a new size only resizes it.
  useEffect(() => {
    const el = box.current;
    if (!el || !points) return undefined;
    const measure = () => ({
      width: Math.max(MIN.width, Math.floor(el.clientWidth)),
      height: Math.max(MIN.height, Math.floor(el.clientHeight) - 30),
    });
    const u = new uPlot(options(cols, chart.visual, palette, text, line, measure()), cols.data as uPlot.AlignedData, el);
    plot.current = u;
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => u.setSize(measure()));
    resize?.observe(el);
    return () => {
      resize?.disconnect();
      u.destroy();
      plot.current = null;
    };
  }, [cols, chart.visual, palette, text, line, points]);

  const capped = rows.length >= BIG_QUERY_LIMIT;
  return (
    <div className="tw:relative tw:flex tw:h-full tw:min-h-0 tw:flex-col" data-testid="big-chart" data-points={points}>
      {points ? (
        <div ref={box} className="tw:min-h-0 tw:flex-1 tw:overflow-hidden tw:text-xs tw:[&_.u-legend]:text-foreground/80" />
      ) : (
        <div className="tw:flex tw:flex-1 tw:items-center tw:justify-center tw:text-sm tw:text-muted-foreground">No data</div>
      )}
      {points ? (
        <div className="tw:pointer-events-none tw:absolute tw:right-1 tw:top-0 tw:text-[10px] tw:text-muted-foreground" title="Drag to zoom in, double click to zoom out">
          {capped ? `First ${BIG_QUERY_LIMIT.toLocaleString('en-US')} rows · ` : ''}
          {points.toLocaleString('en-US')} points
        </div>
      ) : null}
    </div>
  );
}
