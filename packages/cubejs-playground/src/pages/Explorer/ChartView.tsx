import {
  Component, ErrorInfo,
  lazy, ReactNode, Suspense, useEffect, useMemo, useRef, useState,
} from 'react';
import {
  Area, Bar, Brush, CartesianGrid, Cell, ComposedChart, Funnel, FunnelChart, LabelList, Legend, Line, Pie, PieChart,
  PolarAngleAxis, PolarGrid, PolarRadiusAxis, Radar, RadarChart, RadialBar, RadialBarChart, ReferenceArea, ReferenceLine,
  ResponsiveContainer, Scatter, ScatterChart, Sector, SunburstChart, Tooltip, Treemap, XAxis, YAxis, ZAxis,
} from 'recharts';

import { Spinner } from '@/components/kit';

import { DASHBOARD_PALETTES, onColor, readablePalette } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { formatValue, Row } from '../Schema/preview';
import {
  ChartFormat, ChartSpec, chartFields, DURATIONS, MemberKind, rowKey, TEXT_VALUES, textFields, textQueries,
  toCubeQuery,
} from './dashboards';
import { CubeMeta, findMember } from './meta';
import { loadQuery } from './load';
import { useLoader } from './sourceLoad';
import { useDashboardFilters } from './filterContext';
import { laneQuery, localDay } from './lanes';
import {
  bestFit, boxes, candles, cartesian, compact, fitLine, hierarchy, label, Lookup, pairs, points, ranges, referenceAt,
  slices, sunburstRings, total, waterfall,
} from './shape';
import { isBig, VISUAL_BY_ID } from './visuals';

// The maps (MapLibre and the boundaries) load only when a dashboard has one.
const MapVisual = lazy(() => import('./MapVisual'));
// uPlot comes with the first big data visual.
const BigChart = lazy(() => import('./BigChart'));
const LaneTimeline = lazy(() => import('./LaneTimeline'));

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
const CARD = 'var(--card, #fff)';

export { loadQuery };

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

/** The chart's rows, reloaded whenever its query changes (or a dashboard filter that reaches it). */
export function useChartRows(basePath: string, workspaceId: string, chart: ChartSpec, cubes: CubeMeta[] | null) {
  const look = useMemo(() => lookup(cubes), [cubes]);
  const { filtered } = useDashboardFilters();
  const loader = useLoader(basePath, workspaceId);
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
    // With the dashboard's filters that reach it.
    // A lane timeline asks one day (lanes.ts).
    filtered(query, undefined, chart.id).then((q) => laneQuery(q, chart, localDay(new Date()))).then(loader).then(
      (rows) => live && setState({ rows, error: null, loading: false }),
      (e) => live && setState({ rows: null, error: e?.message || 'The query failed', loading: false })
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loader, key, filtered]);

  return { query, look, ...state };
}

/** The values of the fields a text box names, by field: a measure's total, a dimension's first
 * values; null when there is none (or the field is not in the model). Fields still loading are
 * not in the map. */
export function useTextValues(basePath: string, workspaceId: string, chart: ChartSpec, cubes: CubeMeta[] | null) {
  const look = useMemo(() => lookup(cubes), [cubes]);
  const text = chart.element?.text ?? '';
  const { filtered } = useDashboardFilters();
  const loader = useLoader(basePath, workspaceId);
  const queries = useMemo(
    () => (cubes ? textQueries(chart, look.kind) : []),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [text, chart.time, cubes],
  );
  const key = JSON.stringify(queries);
  const [values, setValues] = useState<Map<string, string | null>>(() => new Map());

  useEffect(() => {
    let live = true;
    // The fields the model does not know have no value, once it has arrived.
    const asked = new Set(queries.flatMap((q) => q.fields));
    const start = new Map<string, string | null>();
    if (cubes) textFields(text).filter((f) => !asked.has(f)).forEach((f) => start.set(f, null));
    setValues(start);
    queries.forEach(({ fields, query }) => {
      filtered(query, undefined, chart.id).then(loader).then(
        (rows) => {
          if (!live) return;
          const got = new Map<string, string | null>();
          if (query.measures) {
            fields.forEach((f) => got.set(f, formatValue(rows[0]?.[f], look.type(f))));
          } else {
            const [d] = fields;
            const shown = rows.slice(0, TEXT_VALUES).map((r) => formatValue(r[d], look.type(d))).filter((v): v is string => Boolean(v));
            got.set(d, shown.length ? `${shown.join(', ')}${rows.length > TEXT_VALUES ? ', …' : ''}` : null);
          }
          setValues((v) => new Map([...v, ...got]));
        },
        () => live && setValues((v) => new Map([...v, ...fields.map((f) => [f, null] as const)])),
      );
    });
    return () => {
      live = false;
    };
    // `key` is the queries; `filtered` changes with the dashboard's filters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loader, key, cubes, filtered]);

  return values;
}

/** The element's size, for the drawings recharts has no chart for. */
function useSize<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  useEffect(() => {
    const el = ref.current;
    if (!el) return undefined;
    const measure = () => setSize({ width: el.clientWidth, height: el.clientHeight });
    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, size] as const;
}

/** Whether the element has scrolled into view once (the Animate by Scroll example). */
function useSeen<T extends HTMLElement>(enabled: boolean) {
  const ref = useRef<T>(null);
  const [seen, setSeen] = useState(!enabled || typeof IntersectionObserver === 'undefined');
  useEffect(() => {
    if (seen || !ref.current) return undefined;
    const io = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        setSeen(true);
        io.disconnect();
      }
    }, { threshold: 0.2 });
    io.observe(ref.current);
    return () => io.disconnect();
  }, [seen]);
  return [ref, seen] as const;
}

function Responsive({ children }: { children: any }) {
  return <ResponsiveContainer width="100%" height="100%">{children}</ResponsiveContainer>;
}

/** The Custom Content Of Tooltip example: a card with the label and each series' swatch. */
function TooltipCard({ active, payload, label: title }: any) {
  if (!active || !payload?.length) return null;
  return (
    <div className="tw:min-w-36 tw:rounded-lg tw:border tw:border-border tw:bg-popover tw:px-3 tw:py-2 tw:text-xs tw:text-popover-foreground tw:shadow-lg">
      {title !== undefined && title !== '' ? <div className="tw:mb-1 tw:font-semibold">{String(title)}</div> : null}
      {payload.map((p: any) => (
        <div key={`${p.dataKey}-${p.name}`} className="tw:flex tw:items-center tw:gap-2 tw:py-0.5">
          <span className="tw:size-2 tw:flex-none tw:rounded-full" style={{ background: p.color ?? p.payload?.fill }} />
          <span className="tw:truncate tw:text-muted-foreground">{p.name}</span>
          <span className="tw:ml-auto tw:font-medium tw:tabular-nums">
            {Array.isArray(p.value) ? p.value.map(compact).join(' – ') : compact(p.value)}
          </span>
        </div>
      ))}
    </div>
  );
}

/** A data label on a pill (the Bar Chart With Label Background example). */
function PillLabel(props: any) {
  const {
    x, y, width, height, value, fill,
  } = props;
  if (value == null || x == null) return null;
  const text = compact(value);
  const w = text.length * 6.5 + 10;
  const cx = (x ?? 0) + (width ?? 0) / 2;
  const top = (y ?? 0) - 20 + (height < 0 ? -height : 0);
  return (
    <g>
      <rect x={cx - w / 2} y={top} width={w} height={16} rx={8} fill={fill ?? 'currentColor'} />
      <text x={cx} y={top + 11.5} textAnchor="middle" fontSize={10} fill={ON_COLOR}>{text}</text>
    </g>
  );
}

/** The Custom Shape Bar Chart example: a triangle growing from the base. */
function TriangleBar(props: any) {
  const {
    x, y, width, height, fill,
  } = props;
  if (!(width > 0) || height == null) return null;
  const path = `M${x},${y + height} C${x + width / 3},${y + height} ${x + width / 2},${y + height / 3} ${x + width / 2},${y}
    C${x + width / 2},${y + height / 3} ${x + (2 * width) / 3},${y + height} ${x + width},${y + height} Z`;
  return <path d={path} fill={fill} />;
}

/** The Candlestick example: the wick spans the bar's range, the body open to close. */
function Candle(props: any) {
  const {
    x, y, width, height, payload, upColor, downColor,
  } = props;
  if (!payload || !(width > 0)) return null;
  const { open, close, low, high } = payload;
  const span = high - low || 1;
  const at = (v: number) => y + ((high - v) / span) * height;
  const color = payload.up ? upColor : downColor;
  const bodyTop = at(Math.max(open, close));
  const bodyH = Math.max(1, Math.abs(at(open) - at(close)));
  const mid = x + width / 2;
  return (
    <g stroke={color} fill={color}>
      <line x1={mid} x2={mid} y1={y} y2={y + height} strokeWidth={1.5} />
      <rect x={x + width * 0.15} y={bodyTop} width={width * 0.7} height={bodyH} rx={1.5} fillOpacity={payload.up ? 0.35 : 1} />
    </g>
  );
}

/** The Box Plot example: whiskers to the extremes, the box between the quartiles. */
function BoxShape(props: any) {
  const {
    x, y, width, height, payload, fill,
  } = props;
  if (!payload || !(width > 0)) return null;
  const { qmin, q1, median, q3, qmax } = payload;
  const span = qmax - qmin || 1;
  const at = (v: number) => y + ((qmax - v) / span) * height;
  const mid = x + width / 2;
  const left = x + width * 0.2;
  const w = width * 0.6;
  return (
    <g stroke={fill} fill={fill}>
      <line x1={mid} x2={mid} y1={at(qmax)} y2={at(q3)} strokeWidth={1.5} />
      <line x1={mid} x2={mid} y1={at(q1)} y2={at(qmin)} strokeWidth={1.5} />
      <line x1={left} x2={left + w} y1={at(qmax)} y2={at(qmax)} strokeWidth={1.5} />
      <line x1={left} x2={left + w} y1={at(qmin)} y2={at(qmin)} strokeWidth={1.5} />
      <rect x={left} y={at(q3)} width={w} height={Math.max(1, at(q1) - at(q3))} fillOpacity={0.3} rx={2} />
      <line x1={left} x2={left + w} y1={at(median)} y2={at(median)} strokeWidth={2.5} />
    </g>
  );
}

/** The Custom Active Shape Pie Chart example: the hovered slice grows and names itself. */
function ActiveSlice(props: any) {
  const {
    cx, cy, innerRadius, outerRadius, startAngle, endAngle, fill, payload, percent, value,
  } = props;
  return (
    <g>
      <text x={cx} y={cy - 4} textAnchor="middle" fill="currentColor" fontSize={12} fontWeight={600}>{payload?.name}</text>
      <text x={cx} y={cy + 12} textAnchor="middle" fill="currentColor" fontSize={11}>{`${compact(value)} · ${Math.round((percent ?? 0) * 100)}%`}</text>
      <Sector cx={cx} cy={cy} innerRadius={innerRadius} outerRadius={outerRadius + 6} startAngle={startAngle} endAngle={endAngle} fill={fill} cornerRadius={4} />
      <Sector cx={cx} cy={cy} innerRadius={outerRadius + 9} outerRadius={outerRadius + 12} startAngle={startAngle} endAngle={endAngle} fill={fill} />
    </g>
  );
}

/** A treemap tile: its color, and its name and value when it has room. */
function TreemapCell(props: any) {
  const {
    x, y, width, height, name, value, depth, index, colors, labels, gap,
  } = props;
  if (!(width > 0 && height > 0) || depth === 0) return null;
  const fill = props.fill ?? colors[index % colors.length];
  const g = Math.min(gap ?? 0, width / 4, height / 4);
  return (
    <g>
      <rect x={x + g / 2} y={y + g / 2} width={Math.max(0, width - g)} height={Math.max(0, height - g)} rx={4} fill={fill} fillOpacity={depth === 1 ? 1 : 0.85} />
      {width > 60 && height > 28 ? (
        <>
          <text x={x + 8} y={y + 18} fill={ON_COLOR} fontSize={11} fontWeight={600}>{String(name).slice(0, Math.floor(width / 7))}</text>
          {labels ? <text x={x + 8} y={y + 32} fill={ON_COLOR} fillOpacity={0.85} fontSize={10}>{compact(value)}</text> : null}
        </>
      ) : null}
    </g>
  );
}

/** The Nightingale and Wind Rose examples: equal angles, radius by value, series stacked outward. */
function Rose({
  data, series, color, animate, duration,
}: { data: Record<string, any>[]; series: { key: string; name: string }[]; color: (i: number) => string; animate: boolean; duration: number }) {
  const [ref, { width, height }] = useSize<HTMLDivElement>();
  const [hover, setHover] = useState<string | null>(null);
  const r = Math.max(0, Math.min(width, height) / 2 - 22);
  const totals = data.map((d) => series.reduce((s, x) => s + Math.max(0, d[x.key] ?? 0), 0));
  const max = Math.max(1, ...totals);
  const step = 360 / Math.max(1, data.length);
  const cx = width / 2;
  const cy = height / 2;
  return (
    <div ref={ref} className="tw:relative tw:h-full" data-testid="chart-rose">
      {width > 0 ? (
        <svg width={width} height={height} className={animate ? 'dashboard-rose' : undefined} style={{ animationDuration: `${duration}ms`, transformOrigin: `${cx}px ${cy}px` }}>
          {[0.25, 0.5, 0.75, 1].map((f) => <circle key={f} cx={cx} cy={cy} r={r * f} fill="none" stroke="currentColor" strokeOpacity={0.12} />)}
          {data.map((d, i) => {
            let inner = 0;
            const start = 90 - i * step;
            return (
              <g key={String(d.__x)}>
                {series.map((s, si) => {
                  const v = Math.max(0, d[s.key] ?? 0);
                  const outer = inner + (v / max) * r;
                  const sector = (
                    <Sector
                      key={s.key}
                      cx={cx}
                      cy={cy}
                      innerRadius={inner}
                      outerRadius={outer}
                      startAngle={start}
                      endAngle={start - step + 1.5}
                      fill={series.length > 1 ? color(si) : color(i)}
                      fillOpacity={hover && hover !== `${i}:${s.key}` ? 0.45 : 0.9}
                      onMouseEnter={() => setHover(`${i}:${s.key}`)}
                      onMouseLeave={() => setHover(null)}
                    />
                  );
                  inner = outer;
                  return sector;
                })}
                <text
                  x={cx + (r + 12) * Math.cos(((start - step / 2) * Math.PI) / 180)}
                  y={cy - (r + 12) * Math.sin(((start - step / 2) * Math.PI) / 180)}
                  textAnchor="middle"
                  dominantBaseline="middle"
                  fontSize={10}
                  fill="currentColor"
                >
                  {String(d.__x).slice(0, 10)}
                </text>
              </g>
            );
          })}
        </svg>
      ) : null}
      {hover ? (() => {
        const [i, key] = hover.split(':');
        const d = data[Number(i)];
        const s = series.find((x) => x.key === key);
        return (
          <div className="tw:pointer-events-none tw:absolute tw:left-2 tw:top-2 tw:rounded-md tw:border tw:border-border tw:bg-popover tw:px-2 tw:py-1 tw:text-xs tw:text-popover-foreground tw:shadow">
            {`${d?.__x} · ${s?.name}: ${compact(d?.[key])}`}
          </div>
        );
      })() : null}
    </div>
  );
}

/** The Bundle Size Sunburst example: rings sized to the box with a hole a third of the radius,
 * an arc per category and detail in its own shade, thin card-colored seams, names and values in
 * the tooltip rather than on the arcs. */
function Sunburst({ data, half, tooltip }: { data: ReturnType<typeof sunburstRings>; half: boolean; tooltip: ReactNode }) {
  const [ref, size] = useSize<HTMLDivElement>();
  // Half a circle sits on the bottom edge: its radius can take the whole height.
  const outer = Math.max(0, Math.min(size.width / 2, half ? size.height : size.height / 2) - 8);
  return (
    <div ref={ref} className="tw:h-full tw:w-full">
      {outer > 0 ? (
        <SunburstChart
          width={size.width}
          height={size.height}
          data={data}
          dataKey="value"
          nameKey="name"
          innerRadius={Math.round(outer * 0.34)}
          outerRadius={outer}
          {...(half ? { cy: size.height - 8, startAngle: 180, endAngle: 0 } : {})}
          stroke={CARD}
          textOptions={{ fill: 'none', stroke: 'none' }}
        >
          {tooltip}
        </SunburstChart>
      ) : null}
    </div>
  );
}

// `load` runs another query in the chart's workspace (a point map's route layer).
// `onFormat` changes the chart's format from the visual itself (a map's layers), where it can change.
type Props = {
  chart: ChartSpec; rows: Row[]; look: Lookup; syncId?: string; load?: (query: Record<string, any>) => Promise<Row[]>;
  onFormat?: (patch: Partial<ChartFormat>) => void;
};

const legendLayout = (position: ChartFormat['legend']) => (position === 'right'
  ? { layout: 'vertical' as const, align: 'right' as const, verticalAlign: 'middle' as const }
  : { verticalAlign: position === 'top' ? ('top' as const) : ('bottom' as const) });

const LEGEND_ICON = { circle: 'circle', square: 'square', line: 'plainline' } as const;

/** A visual that throws while drawing (e.g. a map in a browser without WebGL2) shows its error in its
 * own card and leaves the rest of the dashboard standing; it draws again when `resetKey` changes. */
export class VisualBoundary extends Component<{ resetKey: string; children?: ReactNode }, { error: string | null; key: string }> {
  state = { error: null as string | null, key: this.props.resetKey };

  static getDerivedStateFromError(e: unknown) {
    return { error: e instanceof Error ? e.message : String(e) };
  }

  static getDerivedStateFromProps(props: { resetKey: string }, state: { error: string | null; key: string }) {
    return props.resetKey !== state.key ? { error: null, key: props.resetKey } : null;
  }

  componentDidCatch(e: unknown, info: ErrorInfo) {
    console.error('A visual failed to draw', e, info.componentStack);
  }

  render() {
    if (this.state.error === null) return this.props.children;
    return (
      <div role="alert" className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-4 tw:text-center tw:text-xs tw:text-destructive" data-testid="chart-error">
        {`This visual could not be drawn: ${this.state.error}`}
      </div>
    );
  }
}

/** Draws rows that already arrived, as the chart's visual; text boxes and images draw themselves (elements.tsx). */
export function ChartBody(props: Props) {
  if (props.chart.visual === 'text' || props.chart.visual === 'image') return null;
  if (props.chart.visual === 'filledMap' || props.chart.visual === 'pointMap') {
    return (
      <Suspense fallback={<div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner /></div>}>
        <MapVisual chart={props.chart} rows={props.rows} look={props.look} load={props.load} onFormat={props.onFormat} />
      </Suspense>
    );
  }
  if (props.chart.visual === 'laneTimeline') {
    return (
      <Suspense fallback={<div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner /></div>}>
        <LaneTimeline chart={props.chart} rows={props.rows} look={props.look} />
      </Suspense>
    );
  }
  if (isBig(props.chart.visual)) {
    return (
      <Suspense fallback={<div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner /></div>}>
        <BigChart chart={props.chart} rows={props.rows} look={props.look} />
      </Suspense>
    );
  }
  return <VisualBody {...props} />;
}

function VisualBody({
  chart, rows, look, syncId,
}: Props) {
  const { format, visual } = chart;
  // Each color stands out from the card in the current theme (3:1), the dark one included.
  const surface = useThemeColor('--pg-surface');
  const palette: readonly string[] = readablePalette(DASHBOARD_PALETTES[format.palette] ?? DASHBOARD_PALETTES.bossa, surface);
  const color = (i: number) => palette[i % palette.length];
  // Legend clicks hide a series (Click to Focus Legend); hovering one fades the others (Legend with Opacity).
  const [hidden, setHidden] = useState<Set<string>>(() => new Set());
  const [hovered, setHovered] = useState<string | null>(null);
  // Highlight And Zoom: a dragged range on the X-axis.
  const [zoom, setZoom] = useState<{ from: string | null; to: string | null; range: [number, number] | null }>({ from: null, to: null, range: null });
  const duration = DURATIONS[format.duration] ?? DURATIONS.normal;
  const anim = {
    isAnimationActive: format.animate,
    animationDuration: duration,
    animationEasing: format.easing,
  };
  // Slices are named by their category; series by their data key.
  const byName = ['pie', 'donut', 'radialBar', 'scatter', 'bubble'].includes(visual);
  const legendKey = (p: any) => String(byName ? p?.value : (p?.dataKey ?? p?.value));
  const legend = format.legend !== 'none' ? (
    <Legend
      iconType={LEGEND_ICON[format.legendIcon]}
      iconSize={9}
      wrapperStyle={{ fontSize: 11, paddingTop: 4, cursor: 'pointer' }}
      onClick={(p: any) => {
        const k = legendKey(p);
        const next = new Set(hidden);
        if (!next.delete(k)) next.add(k);
        setHidden(next);
      }}
      onMouseEnter={(p: any) => setHovered(legendKey(p))}
      onMouseLeave={() => setHovered(null)}
      formatter={(value: any, entry: any) => (
        <span style={{ opacity: hidden.has(legendKey(entry)) ? 0.4 : 1, textDecoration: hidden.has(legendKey(entry)) ? 'line-through' : undefined }}>{value}</span>
      )}
      {...legendLayout(format.legend)}
    />
  ) : null;
  let tooltip: ReactNode = null;
  if (format.tooltip === 'card') tooltip = <Tooltip content={<TooltipCard />} cursor={{ fill: 'currentColor', fillOpacity: 0.06 }} />;
  if (format.tooltip === 'default') tooltip = <Tooltip contentStyle={TOOLTIP_STYLE} cursor={{ fill: 'currentColor', fillOpacity: 0.06 }} />;
  const grid = format.grid ? <CartesianGrid stroke="currentColor" strokeOpacity={0.1} vertical={format.vertical} horizontal={!format.vertical} /> : null;
  const fade = (key: string) => (hovered && hovered !== key ? 0.25 : 1);
  const visible = <T extends { key: string }>(list: T[]) => list.filter((s) => !hidden.has(s.key));
  const fillOf = (key: string, i: number) => {
    if (format.fill === 'gradient') return `url(#g-${chart.id}-${key})`;
    if (format.fill === 'pattern') return `url(#p-${chart.id}-${key})`;
    return color(i);
  };
  const defs = (list: { key: string }[], vertical = true) => (
    <defs>
      {list.map((s, i) => (
        <linearGradient key={`g${s.key}`} id={`g-${chart.id}-${s.key}`} x1="0" y1="0" x2={vertical ? '0' : '1'} y2={vertical ? '1' : '0'}>
          <stop offset="5%" stopColor={color(i)} stopOpacity={0.95} />
          <stop offset="95%" stopColor={color(i)} stopOpacity={0.35} />
        </linearGradient>
      ))}
      {list.map((s, i) => (
        <pattern key={`p${s.key}`} id={`p-${chart.id}-${s.key}`} width="6" height="6" patternUnits="userSpaceOnUse" patternTransform={`rotate(${45 + i * 30})`}>
          <rect width="6" height="6" fill={color(i)} fillOpacity={0.25} />
          <line x1="0" y1="0" x2="0" y2="6" stroke={color(i)} strokeWidth="3" />
        </pattern>
      ))}
    </defs>
  );
  const axisTitle = (well: 'axis' | 'values', vertical = false) => {
    if (!format.axisTitles) return undefined;
    const fields = chart.wells[well] ?? [];
    const value = fields.map(look.title).join(', ');
    if (!value) return undefined;
    return vertical || well === 'values'
      ? { value, angle: -90, position: 'insideLeft' as const, fill: 'currentColor', fontSize: 11, style: { textAnchor: 'middle' as const } }
      : { value, position: 'insideBottom' as const, offset: -2, fill: 'currentColor', fontSize: 11 };
  };
  // Tick Interval and Automatic X Axis Height: tilted labels get the height they need.
  const xTicks = {
    interval: format.xInterval,
    minTickGap: format.minTickGap,
    angle: format.xAngle,
    textAnchor: format.xAngle ? ('end' as const) : ('middle' as const),
    height: format.xAngle ? ('auto' as const) : 24 + (format.axisTitles ? 14 : 0),
  };
  const yDomain: [any, any] = [format.yMin ?? 'auto', format.yMax ?? 'auto'];
  const labelList = (key: string, position: string, fill?: string) => (format.labels
    ? (
      <LabelList
        dataKey={key}
        position={position as any}
        fontSize={10}
        fill="currentColor"
        formatter={compact}
        content={format.labelBackground ? (p: any) => <PillLabel {...p} fill={fill} /> : undefined}
      />
    )
    : null);
  const pieLabel = (() => {
    if (format.pieLabel === 'percent') return ({ percent }: any) => `${Math.round((percent ?? 0) * 100)}%`;
    if (format.pieLabel === 'value') return ({ value }: any) => compact(value);
    if (format.pieLabel === 'name') return ({ name }: any) => String(name);
    return false as const;
  })();
  const half = format.pieAngle === 'half';
  const angles = half ? { startAngle: 180, endAngle: 0, cy: '75%' } : { startAngle: 90, endAngle: -270 };

  if (visual === 'card') {
    const field = chart.wells.values?.[0];
    const value = total(rows, field);
    let text = '—';
    if (value != null) text = Math.abs(value) >= 100000 ? compact(value) : formatValue(String(Math.round(value * 100) / 100), 'number') ?? '—';
    const trend = chart.wells.axis?.length ? cartesian(rows, chart, look).data : null;
    const tiny = { isAnimationActive: format.animate, animationDuration: duration };
    return (
      <div className="dashboard-pop tw:flex tw:h-full tw:flex-col" data-testid="chart-kpi">
        <div className="tw:flex tw:flex-1 tw:flex-col tw:items-center tw:justify-center">
          <div className="tw:text-4xl tw:font-semibold tw:tabular-nums tw:text-foreground" title={value == null ? '' : String(value)}>{text}</div>
          {field ? <div className="tw:mt-1 tw:text-xs">{look.title(field)}</div> : null}
        </div>
        {trend && trend.length > 1 ? (
          <div className="tw:h-[38%] tw:min-h-8" data-testid="chart-trend">
            <Responsive>
              <ComposedChart data={trend} margin={{ top: 4, right: 0, left: 0, bottom: 0 }}>
                {format.trendStyle === 'bar' ? <Bar dataKey="s0" fill={color(0)} radius={[2, 2, 0, 0]} {...tiny} /> : null}
                {format.trendStyle === 'line' ? <Line dataKey="s0" stroke={color(0)} strokeWidth={2} dot={false} type={format.curve} {...tiny} /> : null}
                {format.trendStyle === 'area' ? <Area dataKey="s0" stroke={color(0)} fill={color(0)} fillOpacity={0.2} strokeWidth={2} type={format.curve} {...tiny} /> : null}
              </ComposedChart>
            </Responsive>
          </div>
        ) : null}
      </div>
    );
  }

  if (visual === 'table') {
    const columns = chart.wells.columns ?? [];
    const right = (c: string) => (look.kind(c) === 'measure' ? 'tw:text-right tw:tabular-nums' : 'tw:text-left');
    return (
      <div className="tw:h-full tw:overflow-auto">
        <table className="tw:w-full tw:border-collapse tw:text-xs tw:text-foreground" data-testid="chart-table">
          {/* The palette's first color heads the table and tints every other row. */}
          <thead className="tw:sticky tw:top-0 tw:z-[1]" style={{ background: color(0), color: onColor(color(0)) }} data-testid="table-head">
            <tr>
              {columns.map((c) => (
                <th key={c} className={`tw:px-2 tw:py-1.5 tw:font-semibold ${right(c)}`}>{look.title(c)}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r, i) => (
              <tr
                // eslint-disable-next-line react/no-array-index-key
                key={i}
                className="tw:hover:bg-accent"
                style={i % 2 ? { background: `color-mix(in srgb, ${color(0)} 10%, transparent)` } : undefined}
              >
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
    const data = slices(rows, chart, look).filter((d) => !hidden.has(d.name));
    const donut = visual === 'donut';
    const keyed = data.map((d) => ({ key: d.name }));
    return (
      <Responsive>
        <PieChart>
          {defs(keyed)}
          {tooltip}
          {legend}
          <Pie
            data={data}
            dataKey="value"
            nameKey="name"
            innerRadius={donut ? '55%' : 0}
            outerRadius={half ? '110%' : '78%'}
            paddingAngle={format.padAngle}
            cornerRadius={format.cornerRadius}
            label={pieLabel}
            activeShape={format.activeShape && donut ? ActiveSlice : undefined}
            stroke={CARD}
            {...angles}
            {...anim}
          >
            {data.map((d, i) => <Cell key={d.name} fill={fillOf(d.name, i)} />)}
          </Pie>
        </PieChart>
      </Responsive>
    );
  }

  if (visual === 'twoLevelPie') {
    const groups = hierarchy(rows, chart, look);
    const outer = groups.flatMap((g, gi) => ((g as any).children ?? [{ name: g.name, value: g.value }]).map((c: any) => ({ ...c, parent: gi })));
    return (
      <Responsive>
        <PieChart>
          {tooltip}
          <Pie data={groups} dataKey="value" nameKey="name" outerRadius="45%" stroke={CARD} label={pieLabel} {...angles} {...anim}>
            {groups.map((g, i) => <Cell key={g.name} fill={color(i)} />)}
          </Pie>
          <Pie data={outer} dataKey="value" nameKey="name" innerRadius="52%" outerRadius="78%" stroke={CARD} paddingAngle={1} cornerRadius={format.cornerRadius} {...angles} {...anim}>
            {outer.map((c, i) => <Cell key={`${c.parent}-${c.name}-${i}`} fill={color(c.parent)} fillOpacity={0.55 + ((i % 3) * 0.15)} />)}
          </Pie>
        </PieChart>
      </Responsive>
    );
  }

  if (visual === 'nightingale' || visual === 'windRose') {
    const rose = visual === 'nightingale'
      ? { data: slices(rows, chart, look).map((s) => ({ __x: s.name, s0: s.value })), series: [{ key: 's0', name: chart.wells.values?.[0] ? look.title(chart.wells.values[0]) : 'Value' }] }
      : cartesian(rows, chart, look);
    return <Rose data={rose.data} series={visible(rose.series)} color={color} animate={format.animate} duration={duration} />;
  }

  if (visual === 'gauge') {
    const field = chart.wells.values?.[0];
    const value = total(rows, field) ?? 0;
    const target = chart.wells.values2?.[0];
    const max = (target ? total(rows, target) : null) ?? format.gaugeMax ?? (value > 0 ? value * 1.25 : 100);
    const share = max > 0 ? Math.min(Math.max(value / max, 0), 1) : 0;
    return <Gauge share={share} value={value} max={max} needle={format.gaugeStyle === 'needle'} color={color} anim={anim} />;
  }

  if (visual === 'radialBar') {
    const data = slices(rows, chart, look, 8).filter((d) => !hidden.has(d.name)).map((d, i) => ({ ...d, fill: color(i) }));
    return (
      <Responsive>
        <RadialBarChart data={data} innerRadius="18%" outerRadius="95%" barSize={10} {...(half ? { startAngle: 180, endAngle: 0, cy: '75%' } : { startAngle: 90, endAngle: -270 })}>
          {tooltip}
          {legend}
          <RadialBar
            dataKey="value"
            background={{ fill: 'currentColor', fillOpacity: 0.06 }}
            cornerRadius={format.cornerRadius + 2}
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
          content={<TreemapCell colors={palette} labels={format.labels} gap={format.treemapGap} />}
          {...anim}
        >
          {tooltip}
        </Treemap>
      </Responsive>
    );
  }

  if (visual === 'sunburst') {
    return <Sunburst data={sunburstRings(hierarchy(rows, chart, look), palette)} half={half} tooltip={tooltip} />;
  }

  if (visual === 'radar') {
    const { data, series } = cartesian(rows, chart, look);
    return (
      <Responsive>
        <RadarChart data={data} outerRadius="72%">
          <PolarGrid stroke="currentColor" strokeOpacity={0.15} />
          <PolarAngleAxis dataKey="__x" tick={{ fontSize: 10, fill: 'currentColor' }} />
          <PolarRadiusAxis tick={false} axisLine={false} domain={[0, format.radarMax ?? 'auto']} />
          {tooltip}
          {legend}
          {series.map((s, i) => (
            <Radar
              key={s.key}
              name={s.name}
              dataKey={s.key}
              hide={hidden.has(s.key)}
              stroke={color(i)}
              fill={color(i)}
              fillOpacity={0.25 * fade(s.key)}
              strokeOpacity={fade(s.key)}
              dot={format.dots !== 'none'}
              {...anim}
            />
          ))}
        </RadarChart>
      </Responsive>
    );
  }

  if (visual === 'scatter' || visual === 'bubble') {
    const groups = points(rows, chart, look);
    const x = chart.wells.values?.[0];
    const y = chart.wells.values2?.[0];
    const fit = format.trendLine ? fitLine(groups.flatMap((g) => g.data)) : [];
    return (
      <Responsive>
        <ScatterChart margin={{ top: 8, right: 12, bottom: 4, left: 0 }} syncId={syncId}>
          {grid}
          <XAxis type="number" dataKey="x" name={x ? look.title(x) : 'x'} tickFormatter={compact} label={axisTitle('values')} {...AXIS} />
          <YAxis type="number" dataKey="y" name={y ? look.title(y) : 'y'} tickFormatter={compact} width={48} domain={yDomain} {...AXIS} />
          <ZAxis type="number" dataKey="z" range={visual === 'bubble' ? [40, 900] : [50, 50]} />
          <Tooltip contentStyle={TOOLTIP_STYLE} cursor={{ strokeDasharray: '3 3' }} />
          {legend}
          {groups.map((g, i) => (
            <Scatter
              key={g.name}
              name={g.name}
              // recharts reads the value axis from the Scatter's own dataKey, before the axis':
              // it must name the points' y, or no point has one and none is drawn.
              dataKey="y"
              data={g.data}
              hide={hidden.has(g.name)}
              fill={color(i)}
              fillOpacity={(visual === 'bubble' ? 0.6 : 0.85) * fade(g.name)}
              line={format.jointLine ? { stroke: color(i), strokeWidth: 1.5 } : false}
              {...anim}
            >
              {format.labels ? <LabelList dataKey="name" position="top" fontSize={9} fill="currentColor" /> : null}
            </Scatter>
          ))}
          {fit.length ? <Scatter name="Best fit" data={fit} line={{ stroke: 'currentColor', strokeDasharray: '5 4' }} shape={() => null as any} legendType="none" isAnimationActive={false} /> : null}
          {referenceLine(format, groups.flatMap((g) => g.data.map((p: any) => p.y)))}
        </ScatterChart>
      </Responsive>
    );
  }

  // ---- Cartesian charts on one ComposedChart ----

  let data: Record<string, any>[] = [];
  let series: { key: string; name: string; kind: 'bar' | 'line' | 'area'; right?: boolean; fill?: string }[] = [];
  let special: ReactNode = null;
  let horizontal = false;
  let stacked = false;
  let percent = false;

  if (['rangeBar', 'timeline', 'candlestick', 'boxPlot', 'waterfall', 'pyramid', 'rangeArea'].includes(visual)) {
    if (visual === 'rangeBar' || visual === 'timeline') {
      data = ranges(rows, chart, look);
      horizontal = visual === 'timeline';
      special = (
        <Bar dataKey="range" name="Range" minPointSize={format.minBarHeight} radius={4} background={format.barBackground ? { fill: 'currentColor', fillOpacity: 0.05 } : undefined} {...anim}>
          {data.map((d, i) => <Cell key={String(d.__x) + i} fill={visual === 'timeline' ? color(i) : color(0)} />)}
        </Bar>
      );
    } else if (visual === 'candlestick') {
      data = candles(rows, chart, look);
      special = <Bar dataKey="range" name="Price" shape={(p: any) => <Candle {...p} upColor={color(1)} downColor={color(5)} />} {...anim} />;
    } else if (visual === 'boxPlot') {
      data = boxes(rows, chart, look);
      special = <Bar dataKey="range" name="Distribution" shape={(p: any) => <BoxShape {...p} fill={color(0)} />} {...anim} />;
    } else if (visual === 'waterfall') {
      data = waterfall(rows, chart, look);
      special = (
        <Bar dataKey="range" name="Value" radius={3} {...anim}>
          {data.map((d) => {
            let fill = color(1);
            if (d.total) fill = color(0);
            else if (!d.up) fill = color(5);
            return <Cell key={d.__x} fill={fill} />;
          })}
          {labelList('value', 'top')}
        </Bar>
      );
    } else if (visual === 'pyramid') {
      data = pairs(rows, chart, look).map((d) => ({ ...d, a: -Math.abs(d.a) }));
      horizontal = true;
      const [a, b] = [chart.wells.values?.[0], chart.wells.values2?.[0]];
      special = (
        <>
          <Bar dataKey="a" name={a ? look.title(a) : 'Left'} stackId="p" fill={fillOf('a', 0)} radius={[4, 0, 0, 4]} hide={hidden.has('a')} {...anim} />
          <Bar dataKey="b" name={b ? look.title(b) : 'Right'} stackId="p" fill={fillOf('b', 1)} radius={[0, 4, 4, 0]} hide={hidden.has('b')} {...anim} />
        </>
      );
      series = [{ key: 'a', name: 'a', kind: 'bar' }, { key: 'b', name: 'b', kind: 'bar' }];
    } else {
      const line = chart.wells.line?.[0];
      data = pairs(rows, chart, look).map((d, i) => ({ ...d, range: [Math.min(d.a, d.b), Math.max(d.a, d.b)], line: line ? Number(rows[i]?.[line] ?? NaN) : undefined }));
      special = (
        <>
          <Area type={format.curve} dataKey="range" name="Range" stroke={color(0)} fill={fillOf('range', 0)} fillOpacity={format.fill === 'solid' ? 0.3 : 1} connectNulls={format.connectNulls} {...anim} />
          {line ? <Line type={format.curve} dataKey="line" name={look.title(line)} stroke={color(1)} strokeWidth={2.5} dot={false} {...anim} /> : null}
        </>
      );
      series = [{ key: 'range', name: 'Range', kind: 'area' }];
    }
  } else if (visual === 'combo') {
    const columns = cartesian(rows, chart, look, 'values');
    const lines = cartesian(rows, { ...chart, wells: { ...chart.wells, legend: [] } }, look, 'values2');
    const byX = new Map(lines.data.map((p) => [`${p.__x}\u0000${p.__x2 ?? ''}`, p]));
    data = columns.data.map((p) => {
      const l = byX.get(`${p.__x}\u0000${p.__x2 ?? ''}`) ?? {};
      const merged: Record<string, any> = { ...p };
      lines.series.forEach((s) => {
        merged[`l_${s.key}`] = l[s.key];
      });
      return merged;
    });
    series = [
      ...columns.series.map((s) => ({ key: s.key, name: s.name, kind: 'bar' as const })),
      ...lines.series.map((s) => ({ key: `l_${s.key}`, name: s.name, kind: format.comboLine, right: true })),
    ];
  } else {
    const c = cartesian(rows, chart, look);
    data = c.data;
    horizontal = ['bar', 'stackedBar', 'percentBar'].includes(visual);
    stacked = ['stackedColumn', 'stackedBar', 'stackedArea', 'percentColumn', 'percentBar', 'percentArea'].includes(visual);
    percent = visual.startsWith('percent');
    let kind: 'bar' | 'line' | 'area' = 'bar';
    if (visual === 'line') kind = 'line';
    else if (['area', 'stackedArea', 'percentArea'].includes(visual)) kind = 'area';
    series = c.series.map((s, i) => ({
      key: s.key, name: s.name, kind, right: format.biaxial && c.series.length > 1 && i === c.series.length - 1,
    }));
  }
  const layoutVertical = horizontal || (format.vertical && ['line', 'area', 'stackedArea', 'percentArea', 'combo', 'rangeArea'].includes(visual));

  // The trend line over the first series (Scatter And Line Of Best Fit, for any chart).
  if (format.trendLine && series.length && !special) {
    const fit = bestFit(data.map((d) => (typeof d[series[0].key] === 'number' ? d[series[0].key] : null)));
    data = data.map((d, i) => ({ ...d, __trend: fit[i] }));
  }
  // Highlight And Zoom: only the dragged range.
  const shown = zoom.range ? data.slice(zoom.range[0], zoom.range[1] + 1) : data;
  const hasRight = series.some((s) => s.right);
  const hasX2 = data.some((d) => d.__x2 !== undefined);
  const allValues = shown.flatMap((d) => series.map((s) => d[s.key]));
  const negatives = allValues.some((v) => typeof v === 'number' && v < 0);
  const valueTick = percent ? (v: number) => `${Math.round(v * 100)}%` : compact;

  const categoryAxis = layoutVertical
    ? <YAxis type="category" dataKey="__x" width={90} label={axisTitle('axis', true)} {...AXIS} />
    : <XAxis dataKey="__x" label={axisTitle('axis')} {...xTicks} {...AXIS} />;
  const valueAxes = layoutVertical ? (
    <>
      <XAxis type="number" xAxisId={0} tickFormatter={valueTick} domain={yDomain} {...AXIS} />
      {hasRight ? <XAxis type="number" xAxisId="r" orientation="top" tickFormatter={valueTick} {...AXIS} /> : null}
    </>
  ) : (
    <>
      <YAxis yAxisId={0} width={48} tickFormatter={valueTick} domain={yDomain} label={axisTitle('values')} {...AXIS} />
      {hasRight ? <YAxis yAxisId="r" orientation="right" width={48} tickFormatter={valueTick} {...AXIS} /> : null}
    </>
  );
  const axisIds = (right?: boolean) => (layoutVertical ? { xAxisId: right ? 'r' : 0 } : { yAxisId: right ? 'r' : 0 });
  let stackOffset: 'expand' | 'sign' | undefined;
  if (percent) stackOffset = 'expand';
  else if (stacked && format.stackBySign) stackOffset = 'sign';
  else if (visual === 'pyramid') stackOffset = 'sign';

  const fillByValue = (() => {
    if (!format.fillByValue || series.length !== 1 || series[0].kind !== 'area') return null;
    const vals = shown.map((d) => d[series[0].key]).filter((v) => typeof v === 'number');
    const max = Math.max(...vals);
    const min = Math.min(...vals);
    if (!(max > 0 && min < 0)) return null;
    const off = max / (max - min);
    return (
      <defs>
        <linearGradient id={`fv-${chart.id}`} x1="0" y1="0" x2="0" y2="1">
          <stop offset={off} stopColor={color(1)} stopOpacity={0.9} />
          <stop offset={off} stopColor={color(5)} stopOpacity={0.9} />
        </linearGradient>
      </defs>
    );
  })();

  const drawn = series.map((s, i) => {
    if (special) return null;
    const last = !stacked || i === series.filter((x) => x.kind === s.kind).length - 1;
    const common = {
      dataKey: s.key,
      name: s.name,
      hide: hidden.has(s.key),
      ...axisIds(s.right),
      ...anim,
    };
    if (s.kind === 'bar') {
      const r = format.barShape === 'rounded' && last ? 4 : 0;
      const radius: [number, number, number, number] = layoutVertical ? [0, r, r, 0] : [r, r, 0, 0];
      return (
        <Bar
          key={s.key}
          {...common}
          stackId={stacked ? 'stack' : undefined}
          fill={fillOf(s.key, i)}
          fillOpacity={fade(s.key)}
          radius={radius}
          minPointSize={format.minBarHeight}
          background={format.barBackground ? { fill: 'currentColor', fillOpacity: 0.05 } : undefined}
          shape={format.barShape === 'triangle' ? TriangleBar : undefined}
        >
          {last ? labelList(s.key, layoutVertical ? 'right' : 'top', color(i)) : null}
        </Bar>
      );
    }
    const dot = (() => {
      if (format.dots === 'dot') return { r: 3, fill: color(i), strokeWidth: 0 };
      if (format.dots === 'ring') return { r: 4, fill: CARD, stroke: color(i), strokeWidth: 2 };
      return false;
    })();
    if (s.kind === 'line') {
      return (
        <Line
          key={s.key}
          {...common}
          type={format.curve}
          stroke={color(i)}
          strokeWidth={2.5}
          strokeOpacity={fade(s.key)}
          strokeDasharray={format.dashed ? '6 4' : undefined}
          dot={dot}
          activeDot={{ r: 5 }}
          connectNulls={format.connectNulls}
        >
          {labelList(s.key, 'top', color(i))}
        </Line>
      );
    }
    let fill = fillOf(s.key, i);
    if (fillByValue) fill = `url(#fv-${chart.id})`;
    else if (format.fill === 'solid') fill = `url(#a-${chart.id}-${s.key})`;
    return (
      <Area
        key={s.key}
        {...common}
        type={format.curve}
        stackId={stacked ? 'stack' : undefined}
        stroke={fillByValue ? `url(#fv-${chart.id})` : color(i)}
        strokeWidth={2}
        strokeOpacity={fade(s.key)}
        strokeDasharray={format.dashed ? '6 4' : undefined}
        fill={fill}
        fillOpacity={fade(s.key)}
        dot={dot}
        connectNulls={format.connectNulls}
      >
        {last ? labelList(s.key, 'top', color(i)) : null}
      </Area>
    );
  });

  return (
    <Responsive>
      <ComposedChart
        data={shown}
        layout={layoutVertical ? 'vertical' : 'horizontal'}
        stackOffset={stackOffset}
        syncId={syncId}
        barCategoryGap={visual === 'pyramid' ? 2 : '18%'}
        margin={{ top: 14, right: 12, left: 0, bottom: 0 }}
        onMouseDown={format.zoom ? (e: any) => e?.activeLabel != null && setZoom({ ...zoom, from: String(e.activeLabel), to: null }) : undefined}
        onMouseMove={format.zoom ? (e: any) => zoom.from && e?.activeLabel != null && setZoom({ ...zoom, to: String(e.activeLabel) }) : undefined}
        onMouseUp={format.zoom ? () => {
          if (zoom.from && zoom.to && zoom.from !== zoom.to) {
            const a = shown.findIndex((d) => d.__x === zoom.from);
            const b = shown.findIndex((d) => d.__x === zoom.to);
            const base = zoom.range ? zoom.range[0] : 0;
            setZoom({ from: null, to: null, range: [base + Math.min(a, b), base + Math.max(a, b)] });
          } else {
            setZoom({ ...zoom, from: null, to: null });
          }
        } : undefined}
        onDoubleClick={format.zoom ? () => setZoom({ from: null, to: null, range: null }) : undefined}
      >
        {defs(series.length ? series : [{ key: 'range' }, { key: 'a' }, { key: 'b' }], !layoutVertical)}
        <defs>
          {series.map((s, i) => (
            <linearGradient key={s.key} id={`a-${chart.id}-${s.key}`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="5%" stopColor={color(i)} stopOpacity={0.5} />
              <stop offset="95%" stopColor={color(i)} stopOpacity={0.04} />
            </linearGradient>
          ))}
        </defs>
        {fillByValue}
        {grid}
        {categoryAxis}
        {hasX2 && !layoutVertical ? <XAxis dataKey="__x2" xAxisId="x2" axisLine={false} tickLine={false} allowDuplicatedCategory={false} fontSize={10} stroke="currentColor" /> : null}
        {valueAxes}
        {tooltip}
        {legend}
        {special}
        {drawn}
        {format.trendLine && !special && series.length ? (
          <Line dataKey="__trend" name="Trend" stroke="currentColor" strokeDasharray="5 4" strokeWidth={1.5} dot={false} legendType="none" isAnimationActive={false} {...axisIds(false)} />
        ) : null}
        {referenceLine(format, allValues, layoutVertical, negatives && format.reference === 'none')}
        {format.zoom && zoom.from && zoom.to ? (
          <ReferenceArea {...(layoutVertical ? { y1: zoom.from, y2: zoom.to } : { x1: zoom.from, x2: zoom.to })} strokeOpacity={0.3} fill="currentColor" fillOpacity={0.1} {...axisIds(false)} />
        ) : null}
        {format.brush && !layoutVertical && data.length > 2 ? <Brush dataKey="__x" height={18} stroke="currentColor" travellerWidth={8} /> : null}
      </ComposedChart>
    </Responsive>
  );
}

/** The Reference Lines examples: average, extremes, zero or a target, labelled. */
function referenceLine(format: ChartFormat, values: unknown[], vertical = false, zeroOnly = false) {
  const kind = zeroOnly ? 'zero' : format.reference;
  const at = referenceAt(kind, values as number[], format.referenceValue);
  if (at == null || kind === 'none') return null;
  const names: Record<string, string> = {
    average: 'Average', max: 'Max', min: 'Min', zero: '', value: 'Target',
  };
  const text = names[kind] ? `${names[kind]} ${compact(at)}` : undefined;
  return (
    <ReferenceLine
      {...(vertical ? { x: at, xAxisId: 0 } : { y: at, yAxisId: 0 })}
      stroke="currentColor"
      strokeOpacity={kind === 'zero' ? 0.4 : 0.8}
      strokeDasharray={kind === 'zero' ? undefined : '4 4'}
      label={text ? {
        value: text, position: vertical ? 'top' : 'insideTopRight', fill: 'currentColor', fontSize: 10,
      } : undefined}
    />
  );
}

/** The Pie Chart With Needle example, or a plain arc. */
function Gauge({
  share, value, max, needle, color, anim,
}: { share: number; value: number; max: number; needle: boolean; color: (i: number) => string; anim: Record<string, any> }) {
  const [ref, { width, height }] = useSize<HTMLDivElement>();
  const cx = width / 2;
  const cy = height * 0.62;
  const r = Math.min(width / 2, height * 0.62) * 0.88;
  const angle = 200 - share * 220;
  const rad = (angle * Math.PI) / 180;
  return (
    <div ref={ref} className="tw:relative tw:h-full" data-testid="chart-gauge">
      <Responsive>
        <PieChart>
          {needle ? (
            <Pie data={[{ v: 1 }, { v: 1 }, { v: 1 }]} dataKey="v" startAngle={200} endAngle={-20} cy="62%" innerRadius="66%" outerRadius="88%" stroke="none" {...anim}>
              <Cell fill={color(5)} />
              <Cell fill={color(3)} />
              <Cell fill={color(1)} />
            </Pie>
          ) : (
            <Pie data={[{ name: 'value', value: share }, { name: 'rest', value: 1 - share }]} dataKey="value" startAngle={200} endAngle={-20} cy="62%" innerRadius="66%" outerRadius="88%" cornerRadius={6} stroke="none" {...anim}>
              <Cell fill={color(0)} />
              <Cell fill="currentColor" fillOpacity={0.12} />
            </Pie>
          )}
        </PieChart>
      </Responsive>
      {needle && width > 0 ? (
        <svg className="tw:pointer-events-none tw:absolute tw:inset-0" width={width} height={height}>
          <g className="dashboard-needle" style={{ transformOrigin: `${cx}px ${cy}px` }}>
            <line x1={cx} y1={cy} x2={cx + r * 0.8 * Math.cos(rad)} y2={cy - r * 0.8 * Math.sin(rad)} stroke="currentColor" strokeWidth={3} strokeLinecap="round" />
            <circle cx={cx} cy={cy} r={5} fill="currentColor" />
          </g>
        </svg>
      ) : null}
      <div className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-[66%] tw:flex tw:flex-col tw:items-center">
        <div className="tw:text-2xl tw:font-semibold tw:tabular-nums tw:text-foreground">{compact(value)}</div>
        <div className="tw:text-[11px]">{`of ${compact(max)} · ${Math.round(share * 100)}%`}</div>
      </div>
    </div>
  );
}

/** A chart with its data: loading, its error, a hint while it asks nothing. */
export function ChartView({
  basePath, workspaceId, chart, cubes, syncId, onFormat,
}: {
  basePath: string; workspaceId: string; chart: ChartSpec; cubes: CubeMeta[] | null; syncId?: string;
  onFormat?: (patch: Partial<ChartFormat>) => void;
}) {
  const {
    query, rows, error, loading, look,
  } = useChartRows(basePath, workspaceId, chart, cubes);
  const [ref, seen] = useSeen<HTMLDivElement>(chart.format.animate && chart.format.animateOnScroll);
  const { filtered } = useDashboardFilters();
  const loader = useLoader(basePath, workspaceId);
  // The route layer's query, narrowed by the filters that reach it too.
  const load = useMemo(
    () => (q: Record<string, any>) => filtered(q, undefined, chart.id).then(loader),
    [loader, filtered, chart.id],
  );
  const spec = VISUAL_BY_ID[chart.visual];

  let body: ReactNode;
  if (!query) {
    const missing = spec.wells.filter((w) => w.required && !(chart.wells[w.id] ?? []).length).map((w) => w.label);
    body = (
      <div className="tw:flex tw:h-full tw:flex-col tw:items-center tw:justify-center tw:gap-2 tw:px-4 tw:text-center tw:text-xs" data-testid="chart-hint">
        <span className="tw:text-primary/60 tw:[&_svg]:size-9">{spec.icon}</span>
        {chart.cube || chartFields(chart).length
          ? `Add fields to ${missing.join(', ') || 'the wells'}.`
          : 'Pick a cube and drag fields from the Data pane.'}
      </div>
    );
  } else if (error) {
    body = (
      <div role="alert" className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-4 tw:text-center tw:text-xs tw:text-destructive" data-testid="chart-error">
        {error}
      </div>
    );
  } else if (!rows) {
    body = <div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner /></div>;
  } else if (!rows.length) {
    body = <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-xs">No data</div>;
  } else {
    body = seen ? (
      <VisualBoundary resetKey={`${chart.visual}|${JSON.stringify(chart.wells)}|${JSON.stringify(chart.format)}`}>
        <ChartBody chart={chart} rows={rows} look={look} syncId={syncId} load={load} onFormat={onFormat} />
      </VisualBoundary>
    ) : null;
  }
  return (
    <div ref={ref} className="tw:relative tw:h-full">
      {loading && rows ? <div className="tw:absolute tw:right-1 tw:top-1 tw:z-[2]"><Spinner /></div> : null}
      {body}
    </div>
  );
}
