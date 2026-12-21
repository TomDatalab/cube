// The big data visuals: uPlot draws hundreds of thousands of points on a canvas, where the SVG
// charts (recharts) slow down past a few thousand. Drag on it to zoom in on X, double click to
// zoom back out; the legend shows the values under the cursor.

import { useEffect, useMemo, useRef } from 'react';
import uPlot from 'uplot';
import 'uplot/dist/uPlot.min.css';

import { DASHBOARD_PALETTES, readablePalette } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { Row } from '../Schema/preview';
import {
  bigColumns, BigColumns, HeatCells, heatCells, stack, XKind,
} from './bigData';
import {
  drawBoxes, drawBubbles, drawCandles, drawHeat,
} from './bigDraw';
import { BIG_QUERY_LIMIT, ChartSpec } from './dashboards';
import { compact, Lookup } from './shape';

type Props = { chart: ChartSpec; rows: Row[]; look: Lookup };
type Visual = ChartSpec['visual'];
type Size = { width: number; height: number };
// Candles: the theme's colors for a rise and a fall.
type Look = { palette: readonly string[]; text: string; line: string; up: string; down: string };
type Plan = { opts: uPlot.Options; data: uPlot.AlignedData };
// What the plans change: always there.
type Options = uPlot.Options & { scales: uPlot.Scales; axes: uPlot.Axis[]; series: uPlot.Series[] };

const MIN = { width: 240, height: 160 };

// A hex color, see-through, to fill under a line.
const faint = (color: string) => (/^#[0-9a-f]{6}$/i.test(color) ? `${color}40` : color);
const shown = (v: number | null | undefined) => (v === null || v === undefined ? '--' : compact(v));
// Years and other numbers under 10,000 in full (1990, not 2K); bigger ones short (25K).
const tick = (v: number) => (Math.abs(v) < 10000 ? String(Math.round(v * 100) / 100) : compact(v));
const ticks = (_: uPlot, splits: number[]) => splits.map(tick);
// Drawn by a `draw` hook, not by uPlot: no line, no points, still in the legend.
const NOT_DRAWN = { paths: () => null, points: { show: false } } as Partial<uPlot.Series>;
const CUSTOM = new Set<Visual>(['bigBubble', 'bigCandlestick', 'bigBoxPlot']);

function xAxisValues(x: XKind, categories: string[]) {
  if (x === 'category') return (_: uPlot, splits: number[]) => splits.map((v) => (Number.isInteger(v) ? categories[v] ?? '' : ''));
  if (x === 'number') return ticks;
  return undefined;
}

function base(x: XKind, categories: string[], xLabel: string, look: Look, size: Size) {
  const axis = {
    stroke: look.text, grid: { stroke: look.line, width: 1 }, ticks: { stroke: look.line, width: 1 }, font: '11px system-ui, sans-serif',
  };
  const xValues = xAxisValues(x, categories);
  return {
    axis,
    opts: {
      ...size,
      // Times are shown as they come (UTC).
      tzDate: (ts: number) => uPlot.tzDate(new Date(ts * 1000), 'Etc/UTC'),
      scales: { x: { time: x === 'time' } } as uPlot.Scales,
      cursor: { drag: { x: true, y: false, setScale: true } },
      legend: { show: true, live: true },
      axes: [
        { ...axis, ...(xValues ? { values: xValues } : {}) },
        { ...axis, values: ticks, size: 56 },
      ] as uPlot.Axis[],
      series: [{ label: xLabel }] as uPlot.Series[],
    } as Options,
  };
}

function lineSeries(visual: Visual, color: string): uPlot.Series {
  const s = { stroke: color, width: 1.25, spanGaps: false } as uPlot.Series;
  switch (visual) {
    case 'bigSpline': return { ...s, paths: uPlot.paths.spline!(), points: { show: false } };
    case 'bigStepped': return { ...s, paths: uPlot.paths.stepped!({ align: 1 }), points: { show: false } };
    case 'bigArea': case 'bigStackedArea': return { ...s, fill: faint(color), points: { show: false } };
    case 'bigScatter': return { ...s, paths: () => null, points: { show: true, size: 3, width: 0, fill: color, stroke: color } };
    case 'bigColumn': case 'bigStackedColumn': case 'bigBar':
      return { ...s, fill: faint(color), paths: uPlot.paths.bars!({ size: [0.6, 100] }), points: { show: false } };
    default: return { ...s, points: { show: false } };
  }
}

/** Every visual but the heat map: one series per field after X. */
function seriesPlan(cols: BigColumns, visual: Visual, look: Look, size: Size): Plan {
  const { axis, opts } = base(cols.x, cols.categories, cols.xLabel, look, size);
  const color = (i: number) => look.palette[i % look.palette.length];
  const ys = cols.data.slice(1) as (number | null)[][];
  let data = cols.data as uPlot.AlignedData;

  if (visual === 'bigStackedArea' || visual === 'bigStackedColumn') {
    // Drawn on top of each other; the legend shows each value as it is.
    data = [cols.data[0], ...stack(ys)];
    opts.series.push(...cols.series.map((s, i) => ({
      ...lineSeries(visual, color(i)),
      label: s.label,
      value: (_u: uPlot, _v: number, _si: number, idx: number | null) => (idx === null || idx === undefined ? '--' : shown(ys[i][idx])),
    })));
    if (cols.series.length > 1) opts.bands = cols.series.slice(1).map((_, i) => ({ series: [i + 2, i + 1] as [number, number] }));
  } else if (visual === 'bigBand') {
    // The low and the high outline the band, its fields' lines run through it.
    opts.series.push(...cols.series.map((s, i) => (s.well === 'low' || s.well === 'high'
      ? { label: s.label, stroke: color(0), width: 1, points: { show: false } }
      : { ...lineSeries('bigLine', color(i)), label: s.label })));
    const low = cols.series.findIndex((s) => s.well === 'low') + 1;
    const high = cols.series.findIndex((s) => s.well === 'high') + 1;
    if (low && high) opts.bands = [{ series: [high, low], fill: faint(color(0)) }];
  } else if (visual === 'bigDualAxis') {
    opts.series.push(...cols.series.map((s, i) => ({ ...lineSeries('bigLine', color(i)), label: s.label, scale: s.well === 'values2' ? 'y2' : 'y' })));
    opts.axes.push({ ...axis, scale: 'y2', side: 1, grid: { show: false }, values: ticks, size: 56 });
  } else if (CUSTOM.has(visual)) {
    opts.series.push(...cols.series.map((s, i) => ({
      ...NOT_DRAWN, label: s.label, stroke: color(i), ...(s.well === 'size' ? { scale: 'size' } : {}),
    })));
    const draw = visual === 'bigBubble'
      ? (u: uPlot) => drawBubbles(u, u.data[2] as (number | null)[], color(0))
      : visual === 'bigCandlestick'
        ? (u: uPlot) => drawCandles(u, look.up, look.down)
        : (u: uPlot) => drawBoxes(u, color(0));
    opts.hooks = { draw: [draw] };
    // Room at both ends for the first and last marks.
    if (visual !== 'bigBubble') opts.scales.x = { ...opts.scales.x, range: (_u, lo, hi) => pad(lo, hi) };
  } else {
    opts.series.push(...cols.series.map((s, i) => ({ ...lineSeries(visual, color(i)), label: s.label })));
  }

  if (visual === 'bigBar') {
    // Bars on their side: X down the left, values along the bottom.
    opts.scales.x = { ...opts.scales.x, ori: 1, dir: -1 };
    opts.scales.y = { ori: 0, dir: 1 };
    opts.axes[0] = { ...opts.axes[0], side: 3, size: 80 };
    opts.axes[1] = { ...opts.axes[1], side: 2, size: 40 };
  }
  if (visual === 'bigSparkline') {
    opts.axes = opts.axes.map((a) => ({ ...a, show: false }));
    opts.legend = { show: false };
    opts.padding = [4, 2, 4, 2];
  }
  return { opts: opts as uPlot.Options, data };
}

const pad = (lo: number, hi: number): [number, number] => {
  const room = hi > lo ? (hi - lo) * 0.02 : 1;
  return [lo - room, hi + room];
};

function heatPlan(heat: HeatCells, look: Look, size: Size): Plan {
  const { opts } = base(heat.x, heat.categories, heat.xLabel, look, size);
  const n = heat.yCategories.length;
  opts.scales.y = { range: () => [-0.5, n - 0.5] };
  opts.scales.x = { ...opts.scales.x, range: (_u, lo, hi) => pad(lo, hi) };
  opts.axes[1] = {
    ...opts.axes[1],
    values: (_: uPlot, splits: number[]) => splits.map((v) => (Number.isInteger(v) ? heat.yCategories[v] ?? '' : '')),
    // Room for the longest name (11px text), within reason.
    size: Math.min(180, Math.max(40, 14 + 6.5 * Math.max(0, ...heat.yCategories.map((c) => c.length)))),
  };
  opts.series.push({
    ...NOT_DRAWN,
    label: heat.yLabel,
    stroke: look.palette[0],
    value: (_u: uPlot, v: number) => (v === null || v === undefined ? '--' : heat.yCategories[v] ?? '--'),
  });
  opts.hooks = { draw: [(u: uPlot) => drawHeat(u, heat.values, heat.range, look.palette[0])] };
  return { opts: opts as uPlot.Options, data: heat.data as uPlot.AlignedData };
}

export default function BigChart({ chart, rows, look }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const surface = useThemeColor('--pg-surface');
  const text = useThemeColor('--pg-muted');
  const line = useThemeColor('--pg-hairline');
  const up = useThemeColor('--pg-success');
  const down = useThemeColor('--pg-alert-error-text');
  const palette = useMemo(
    () => readablePalette(DASHBOARD_PALETTES[chart.format.palette] ?? DASHBOARD_PALETTES.bossa, surface),
    [chart.format.palette, surface],
  );
  const heat = chart.visual === 'bigHeatmap';
  const cells = useMemo(
    () => (heat ? heatCells(rows, chart, look) : bigColumns(rows, chart, look)),
    [rows, chart.wells, chart.time, chart.visual, look],
  );
  const points = cells.data[0].length;

  // A new chart for new data, a new visual or a new theme; a new size only resizes it.
  useEffect(() => {
    const el = box.current;
    if (!el || !points) return undefined;
    const measure = () => ({
      width: Math.max(MIN.width, Math.floor(el.clientWidth)),
      height: Math.max(chart.visual === 'bigSparkline' ? 40 : MIN.height, Math.floor(el.clientHeight) - (chart.visual === 'bigSparkline' ? 0 : 30)),
    });
    const theme = {
      palette, text, line, up, down,
    };
    const plan = heat ? heatPlan(cells as HeatCells, theme, measure()) : seriesPlan(cells as BigColumns, chart.visual, theme, measure());
    const u = new uPlot(plan.opts, plan.data, el);
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => u.setSize(measure()));
    resize?.observe(el);
    return () => {
      resize?.disconnect();
      u.destroy();
    };
  }, [cells, chart.visual, palette, text, line, up, down, points]);

  const capped = rows.length >= BIG_QUERY_LIMIT;
  return (
    <div className="tw:relative tw:flex tw:h-full tw:min-h-0 tw:flex-col" data-testid="big-chart" data-points={points}>
      {points ? (
        <div ref={box} className="tw:min-h-0 tw:flex-1 tw:overflow-hidden tw:text-xs tw:[&_.u-legend]:text-foreground/80" />
      ) : (
        <div className="tw:flex tw:flex-1 tw:items-center tw:justify-center tw:text-sm tw:text-muted-foreground">No data</div>
      )}
      {points && chart.visual !== 'bigSparkline' ? (
        <div className="tw:pointer-events-none tw:absolute tw:right-1 tw:top-0 tw:text-[10px] tw:text-muted-foreground" title="Drag to zoom in, double click to zoom out">
          {capped ? `First ${BIG_QUERY_LIMIT.toLocaleString('en-US')} rows · ` : ''}
          {points.toLocaleString('en-US')} {heat ? 'cells' : 'points'}
        </div>
      ) : null}
    </div>
  );
}
