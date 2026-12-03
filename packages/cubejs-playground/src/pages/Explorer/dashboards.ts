// Dashboards: workspace objects of type `dashboard` whose content is the
// JSON below. The server's RBAC decides who reads (`read_objects`) and who
// writes (`write_objects`) them; `canWrite` says which one the caller has.

import { authHeaders, onUnauthorized, WORKSPACE_HEADER } from '../../shared/auth';
import { sessionFetchJson } from '../../shared/helpers';

import {
  isElement, PALETTE_IDS, PaletteId, VISUAL_BY_ID, VISUAL_IDS, VisualId, WellId,
} from './visuals';

export const OBJECT_TYPE = 'dashboard';
export const SCHEMA = 2;
export const GRID_COLUMNS = 12;
export const QUERY_LIMIT = 1000;
export const TOP_SLICES = 12;

export const GRANULARITIES = ['day', 'week', 'month', 'quarter', 'year'] as const;
export type Granularity = (typeof GRANULARITIES)[number];

export const DATE_RANGES = ['Today', 'Last 7 days', 'Last 30 days', 'Last 12 months', 'This year', 'All time'] as const;
export type DateRange = (typeof DATE_RANGES)[number];

export const LEGEND_POSITIONS = ['none', 'top', 'bottom', 'right'] as const;
export type LegendPosition = (typeof LEGEND_POSITIONS)[number];

export type Wells = Partial<Record<WellId, string[]>>;

export const CURVES = ['monotone', 'linear', 'natural', 'basis', 'bump', 'step'] as const;
export const DOTS = ['none', 'dot', 'ring'] as const;
export const REFERENCES = ['none', 'average', 'max', 'min', 'zero', 'value'] as const;
export const FILLS = ['solid', 'gradient', 'pattern'] as const;
export const BAR_SHAPES = ['rounded', 'square', 'triangle'] as const;
export const PIE_LABELS = ['none', 'percent', 'value', 'name'] as const;
export const LEGEND_ICONS = ['circle', 'square', 'line'] as const;
export const TOOLTIPS = ['card', 'default', 'none'] as const;
export const DURATIONS = { fast: 400, normal: 900, slow: 1600 } as const;
export const EASINGS = ['ease-out', 'ease-in-out', 'ease', 'linear'] as const;
export const TREND_STYLES = ['area', 'line', 'bar'] as const;
// XAxis `interval` (the Tick Interval example): what hides labels that do not fit, or every N+1-th.
export const X_INTERVALS = ['preserveStart', 'preserveEnd', 'preserveStartEnd', 'equidistantPreserveStart', 'equidistantPreserveEnd', 0, 1, 2, 3] as const;
export type XInterval = (typeof X_INTERVALS)[number];

export type ChartFormat = {
  showTitle: boolean;
  legend: LegendPosition;
  legendIcon: (typeof LEGEND_ICONS)[number];
  tooltip: (typeof TOOLTIPS)[number];
  labels: boolean;
  labelBackground: boolean;
  palette: PaletteId;
  fill: (typeof FILLS)[number];
  grid: boolean;
  axisTitles: boolean;
  xInterval: XInterval;
  minTickGap: number;
  xAngle: 0 | -45;
  yMin: number | null;
  yMax: number | null;
  vertical: boolean;
  biaxial: boolean;
  curve: (typeof CURVES)[number];
  dashed: boolean;
  dots: (typeof DOTS)[number];
  connectNulls: boolean;
  fillByValue: boolean;
  stackBySign: boolean;
  barShape: (typeof BAR_SHAPES)[number];
  barBackground: boolean;
  minBarHeight: number;
  reference: (typeof REFERENCES)[number];
  referenceValue: number | null;
  trendLine: boolean;
  brush: boolean;
  zoom: boolean;
  comboLine: 'line' | 'area';
  jointLine: boolean;
  pieAngle: 'full' | 'half';
  padAngle: number;
  cornerRadius: number;
  activeShape: boolean;
  pieLabel: (typeof PIE_LABELS)[number];
  gaugeStyle: 'arc' | 'needle';
  gaugeMax: number | null;
  radarMax: number | null;
  treemapGap: number;
  trendStyle: (typeof TREND_STYLES)[number];
  animate: boolean;
  duration: keyof typeof DURATIONS;
  easing: (typeof EASINGS)[number];
  animateOnScroll: boolean;
};

export type Layout = { x: number; y: number; w: number; h: number };

export const TEXT_SIZES = [12, 14, 16, 20, 24, 32, 40, 56] as const;
export const ALIGNS = ['left', 'center', 'right'] as const;
export const TONES = ['foreground', 'muted', 'primary'] as const;
export const IMAGE_FITS = ['contain', 'cover', 'fill'] as const;
export const TEXT_EFFECTS = ['none', 'ticker', 'typewriter', 'fadeIn', 'slideUp', 'pulse', 'shimmer', 'glow'] as const;
export const EFFECT_SPEEDS = ['slow', 'normal', 'fast'] as const;
// An image travels inside the dashboard: keep logos small.
export const MAX_IMAGE_BYTES = 2 * 1024 * 1024;

/** A text box's text and look, or an image (as a data URL) and its fit. */
export type ElementSpec = {
  text: string;
  fontSize: (typeof TEXT_SIZES)[number];
  bold: boolean;
  italic: boolean;
  align: (typeof ALIGNS)[number];
  valign: 'top' | 'middle' | 'bottom';
  tone: (typeof TONES)[number];
  background: boolean;
  effect: (typeof TEXT_EFFECTS)[number];
  speed: (typeof EFFECT_SPEEDS)[number];
  // The ticker runs to the left, or to the right.
  direction: 'left' | 'right';
  image: { src: string; name: string; mime: string } | null;
  alt: string;
  fit: (typeof IMAGE_FITS)[number];
  link: string;
};

export const defaultElement = (): ElementSpec => ({
  text: '', fontSize: 16, bold: false, italic: false, align: 'left', valign: 'top', tone: 'foreground', background: false,
  effect: 'none', speed: 'normal', direction: 'left',
  image: null, alt: '', fit: 'contain', link: '',
});

/** A data URL of an image type, split; null for anything else. */
export function parseDataUrl(src: unknown): { mime: string; base64: string } | null {
  if (typeof src !== 'string') return null;
  const m = /^data:(image\/(?:png|jpeg|gif|webp|svg\+xml));base64,([A-Za-z0-9+/=\s]+)$/.exec(src);
  return m ? { mime: m[1], base64: m[2].replace(/\s/g, '') } : null;
}

export type ChartSpec = {
  id: string;
  visual: VisualId;
  title: string;
  layout: Layout;
  cube: string | null;
  wells: Wells;
  // The time field's bucket, and the range it filters (on `filter` when no
  // time field is in a well).
  time: { granularity: Granularity; dateRange: DateRange; filter: string | null };
  format: ChartFormat;
  // Text boxes and images only.
  element?: ElementSpec;
};

export type Dashboard = {
  id: string;
  workspaceId: string;
  name: string;
  version: number;
  canWrite: boolean;
  updatedAt?: string;
  updatedBy?: string;
  charts: ChartSpec[];
  settings: DashboardSettings;
};

export type DashboardSummary = Omit<Dashboard, 'charts' | 'settings'>;

export const defaultFormat = (): ChartFormat => ({
  showTitle: true,
  legend: 'bottom',
  legendIcon: 'circle',
  tooltip: 'card',
  labels: false,
  labelBackground: false,
  palette: 'bossa',
  fill: 'solid',
  grid: true,
  axisTitles: false,
  xInterval: 'preserveEnd',
  minTickGap: 16,
  xAngle: 0,
  yMin: null,
  yMax: null,
  vertical: false,
  biaxial: false,
  curve: 'monotone',
  dashed: false,
  dots: 'none',
  connectNulls: false,
  fillByValue: false,
  stackBySign: false,
  barShape: 'rounded',
  barBackground: false,
  minBarHeight: 0,
  reference: 'none',
  referenceValue: null,
  trendLine: false,
  brush: false,
  zoom: false,
  comboLine: 'line',
  jointLine: false,
  pieAngle: 'full',
  padAngle: 2,
  cornerRadius: 4,
  activeShape: true,
  pieLabel: 'none',
  gaugeStyle: 'arc',
  gaugeMax: null,
  radarMax: null,
  treemapGap: 2,
  trendStyle: 'area',
  animate: true,
  duration: 'normal',
  easing: 'ease-out',
  animateOnScroll: true,
});

export type DashboardSettings = { sync: boolean };
export const defaultSettings = (): DashboardSettings => ({ sync: true });

let counter = 0;
export function newChartId(existing: { id: string }[]): string {
  const taken = new Set(existing.map((c) => c.id));
  let id: string;
  do {
    counter += 1;
    id = `c${Date.now().toString(36)}${counter}`;
  } while (taken.has(id));
  return id;
}

export function newChart(visual: VisualId, at: Partial<Layout>, existing: ChartSpec[]): ChartSpec {
  const spec = VISUAL_BY_ID[visual];
  return {
    id: newChartId(existing),
    visual,
    title: spec.label,
    layout: { x: at.x ?? 0, y: at.y ?? 9999, w: at.w ?? spec.size.w, h: at.h ?? spec.size.h },
    cube: null,
    wells: {},
    time: { granularity: 'month', dateRange: 'All time', filter: null },
    format: isElement(visual) ? { ...defaultFormat(), showTitle: false } : defaultFormat(),
    ...(isElement(visual) ? { element: { ...defaultElement(), text: visual === 'text' ? 'Text' : '' } } : {}),
  };
}

function parseElement(raw: unknown): ElementSpec {
  const e = isObject(raw) ? raw : {};
  const d = defaultElement();
  const pick = <T,>(v: unknown, list: readonly T[], fb: T) => (list.includes(v as T) ? (v as T) : fb);
  const img = isObject(e.image) && parseDataUrl(e.image.src) ? {
    src: String(e.image.src), name: typeof e.image.name === 'string' ? e.image.name : 'image', mime: parseDataUrl(e.image.src)!.mime,
  } : null;
  return {
    text: typeof e.text === 'string' ? e.text : d.text,
    fontSize: pick(e.fontSize, TEXT_SIZES, d.fontSize),
    bold: e.bold === true,
    italic: e.italic === true,
    align: pick(e.align, ALIGNS, d.align),
    valign: pick(e.valign, ['top', 'middle', 'bottom'] as const, d.valign),
    tone: pick(e.tone, TONES, d.tone),
    background: e.background === true,
    effect: pick(e.effect, TEXT_EFFECTS, d.effect),
    speed: pick(e.speed, EFFECT_SPEEDS, d.speed),
    direction: pick(e.direction, ['left', 'right'] as const, d.direction),
    image: img,
    alt: typeof e.alt === 'string' ? e.alt : '',
    fit: pick(e.fit, IMAGE_FITS, d.fit),
    // Only web links: no javascript: or data: URLs behind a click.
    link: typeof e.link === 'string' && /^https?:\/\//i.test(e.link) ? e.link : '',
  };
}

/** The chart as another visual: the wells it shares keep their fields. */
export function changeVisual(chart: ChartSpec, visual: VisualId): ChartSpec {
  const spec = VISUAL_BY_ID[visual];
  const wells: Wells = {};
  spec.wells.forEach((w) => {
    const fields = chart.wells[w.id];
    if (fields?.length) wells[w.id] = w.max ? fields.slice(0, w.max) : fields;
  });
  const title = chart.title === VISUAL_BY_ID[chart.visual].label ? spec.label : chart.title;
  const element = isElement(visual) ? (chart.element ?? { ...defaultElement(), text: visual === 'text' ? 'Text' : '' }) : undefined;
  const next: ChartSpec = { ...chart, visual, wells, title };
  if (element) next.element = element;
  else delete next.element;
  return next;
}

const isObject = (v: unknown): v is Record<string, any> => typeof v === 'object' && v !== null && !Array.isArray(v);
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []);
const int = (v: unknown, min: number, fallback: number) => (Number.isInteger(v) && (v as number) >= min ? (v as number) : fallback);

// Schema 1's chart types, as visuals.
const V1_VISUALS: Record<string, VisualId> = { bar: 'column', line: 'line', area: 'area', pie: 'donut', kpi: 'card', table: 'table' };

const ONE_OF: Partial<Record<keyof ChartFormat, readonly unknown[]>> = {
  legend: LEGEND_POSITIONS,
  legendIcon: LEGEND_ICONS,
  tooltip: TOOLTIPS,
  palette: PALETTE_IDS,
  fill: FILLS,
  xInterval: X_INTERVALS,
  xAngle: [0, -45],
  curve: CURVES,
  dots: DOTS,
  barShape: BAR_SHAPES,
  reference: REFERENCES,
  comboLine: ['line', 'area'],
  pieAngle: ['full', 'half'],
  pieLabel: PIE_LABELS,
  gaugeStyle: ['arc', 'needle'],
  trendStyle: TREND_STYLES,
  duration: Object.keys(DURATIONS),
  easing: EASINGS,
};
const NULLABLE = new Set<keyof ChartFormat>(['yMin', 'yMax', 'referenceValue', 'gaugeMax', 'radarMax']);

/** A stored format over the defaults: what does not fit its option keeps the default. */
export function parseFormat(raw: unknown, legacy?: Record<string, any>): ChartFormat {
  const f = isObject(raw) ? raw : {};
  const out = defaultFormat() as Record<string, any>;
  (Object.keys(out) as (keyof ChartFormat)[]).forEach((key) => {
    const v = f[key];
    const d = out[key];
    if (v === undefined) return;
    const allowed = ONE_OF[key];
    if (allowed) {
      if (allowed.includes(v)) out[key] = v;
    } else if (NULLABLE.has(key)) {
      out[key] = typeof v === 'number' && Number.isFinite(v) ? v : null;
    } else if (typeof d === 'boolean') {
      if (typeof v === 'boolean') out[key] = v;
    } else if (typeof d === 'number') {
      if (typeof v === 'number' && Number.isFinite(v) && v >= 0) out[key] = v;
    }
  });
  // The first interval choices.
  if (f.xInterval === 'auto') out.xInterval = 'preserveEnd';
  if (f.xInterval === 'all') out.xInterval = 0;
  // Schema 2's first format had `smooth`; schema 1 had `options.legend`.
  if (f.smooth === false && f.curve === undefined) out.curve = 'linear';
  if (legacy && legacy.legend === false && f.legend === undefined) out.legend = 'none';
  return out as ChartFormat;
}

function parseChart(raw: unknown, index: number): ChartSpec | null {
  if (!isObject(raw)) return null;
  // Schema 1: `type` and `query`.
  const legacy = !raw.visual && typeof raw.type === 'string';
  const visual: VisualId | undefined = legacy ? V1_VISUALS[raw.type] : raw.visual;
  if (!visual || !VISUAL_IDS.includes(visual)) return null;
  const spec = VISUAL_BY_ID[visual];
  const layout = isObject(raw.layout) ? raw.layout : {};

  let cube: string | null = null;
  let wells: Wells = {};
  let time: ChartSpec['time'] = { granularity: 'month', dateRange: 'All time', filter: null };
  if (legacy) {
    const q = isObject(raw.query) ? raw.query : {};
    cube = typeof q.cube === 'string' ? q.cube : null;
    const measures = strings(q.measures);
    const dims = strings(q.dimensions);
    const td = isObject(q.timeDimension) && typeof q.timeDimension.dimension === 'string' ? q.timeDimension : null;
    if (td && GRANULARITIES.includes(td.granularity)) time.granularity = td.granularity;
    if (td && DATE_RANGES.includes(td.dateRange)) time.dateRange = td.dateRange;
    const axis = td?.granularity ? [td.dimension] : dims.slice(0, 1);
    const rest = td?.granularity ? dims : dims.slice(1);
    if (td && !td.granularity) time.filter = td.dimension;
    if (visual === 'table') wells = { columns: [...axis, ...rest, ...measures] };
    else if (visual === 'card') wells = { values: measures.slice(0, 1) };
    else wells = { axis, values: visual === 'donut' ? measures.slice(0, 1) : measures, legend: visual === 'donut' ? [] : rest.slice(0, 1) };
  } else {
    cube = typeof raw.cube === 'string' ? raw.cube : null;
    const w = isObject(raw.wells) ? raw.wells : {};
    spec.wells.forEach((well) => {
      const fields = strings(w[well.id]);
      if (fields.length) wells[well.id] = well.max ? fields.slice(0, well.max) : fields;
    });
    const t = isObject(raw.time) ? raw.time : {};
    time = {
      granularity: GRANULARITIES.includes(t.granularity) ? t.granularity : 'month',
      dateRange: DATE_RANGES.includes(t.dateRange) ? t.dateRange : 'All time',
      filter: typeof t.filter === 'string' ? t.filter : null,
    };
  }
  Object.keys(wells).forEach((k) => {
    if (!wells[k as WellId]?.length) delete wells[k as WellId];
  });

  return {
    id: typeof raw.id === 'string' && raw.id ? raw.id : `c${index}`,
    visual,
    title: typeof raw.title === 'string' ? raw.title : spec.label,
    layout: {
      x: Math.min(int(layout.x, 0, 0), GRID_COLUMNS - 1),
      y: int(layout.y, 0, 0),
      w: Math.min(int(layout.w, 1, spec.size.w), GRID_COLUMNS),
      h: int(layout.h, 1, spec.size.h),
    },
    cube,
    wells,
    time,
    format: parseFormat(raw.format, legacy ? raw.options : undefined),
    ...(isElement(visual) ? { element: parseElement(raw.element) } : {}),
  };
}

/** The charts of stored content; anything unreadable comes back as a warning. */
export function parseContent(text: string): { charts: ChartSpec[]; settings: DashboardSettings; warning?: string } {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return { charts: [], settings: defaultSettings(), warning: 'The saved dashboard could not be read; it opens empty.' };
  }
  if (!isObject(raw) || !Array.isArray(raw.charts)) {
    return { charts: [], settings: defaultSettings(), warning: 'The saved dashboard could not be read; it opens empty.' };
  }
  const settings: DashboardSettings = { sync: !(isObject(raw.settings) && raw.settings.sync === false) };
  const charts = raw.charts.map(parseChart);
  const kept = charts.filter((c): c is ChartSpec => c != null);
  const ids = new Set<string>();
  kept.forEach((c, i) => {
    if (ids.has(c.id)) c.id = `${c.id}-${i}`;
    ids.add(c.id);
  });
  const warning = kept.length < charts.length ? `${charts.length - kept.length} chart(s) could not be read and were left out.` : undefined;
  return warning ? { charts: kept, settings, warning } : { charts: kept, settings };
}

export function serialize(charts: ChartSpec[], settings?: DashboardSettings): string {
  return JSON.stringify(settings ? { schema: SCHEMA, settings, charts } : { schema: SCHEMA, charts });
}

export type MemberKind = 'measure' | 'dimension' | 'time';

/** Every field the chart's wells hold, in well order, once each. */
export function chartFields(chart: ChartSpec): string[] {
  const seen = new Set<string>();
  VISUAL_BY_ID[chart.visual].wells.forEach((w) => (chart.wells[w.id] ?? []).forEach((f) => seen.add(f)));
  return [...seen];
}

/** The row key of a field in `/load` answers: a time field carries its granularity. */
export const rowKey = (field: string, kind: MemberKind | undefined, chart: ChartSpec) => (
  kind === 'time' ? `${field}.${chart.time.granularity}` : field
);

/** The chart's `/load` query, or null while a required well is empty. */
export function toCubeQuery(chart: ChartSpec, kindOf: (field: string) => MemberKind | undefined): Record<string, any> | null {
  if (isElement(chart.visual)) return null;
  const spec = VISUAL_BY_ID[chart.visual];
  if (spec.wells.some((w) => w.required && !(chart.wells[w.id] ?? []).length)) return null;
  const fields = chartFields(chart);
  if (!fields.length) return null;
  const measures = fields.filter((f) => kindOf(f) === 'measure');
  const dimensions = fields.filter((f) => kindOf(f) === 'dimension');
  const times = fields.filter((f) => kindOf(f) === 'time');
  const query: Record<string, any> = { limit: QUERY_LIMIT };
  if (measures.length) query.measures = measures;
  if (dimensions.length) query.dimensions = dimensions;
  const range = chart.time.dateRange !== 'All time' ? { dateRange: chart.time.dateRange } : {};
  if (times.length) {
    query.timeDimensions = times.map((t, i) => ({ dimension: t, granularity: chart.time.granularity, ...(i === 0 ? range : {}) }));
    query.order = { [times[0]]: 'asc' };
  } else {
    if (chart.time.filter && range.dateRange) query.timeDimensions = [{ dimension: chart.time.filter, ...range }];
    if (measures.length && !['table', 'card', 'scatter', 'bubble'].includes(chart.visual)) query.order = { [measures[0]]: 'desc' };
  }
  return query;
}

// ---- API ----

export type WorkspaceSummary = { id: string; name: string; organizationId: string; organizationName: string };

const base = (basePath: string) => basePath.replace(/\/$/, '');

async function send(url: string, method: string, body?: unknown): Promise<{ status: number; body: any }> {
  const response = await fetch(url, {
    method,
    headers: { ...authHeaders(), ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  onUnauthorized(response);
  let parsed: any = null;
  try {
    parsed = await response.json();
  } catch {
    // An empty body (204) or not JSON.
  }
  return { status: response.status, body: parsed };
}

const failure = (r: { status: number; body: any }) => new Error(r.body?.error || `HTTP ${r.status}`);

function summary(o: any, canWrite?: boolean): DashboardSummary {
  return {
    id: String(o.id),
    workspaceId: String(o.workspaceId),
    name: String(o.name ?? ''),
    version: Number(o.version ?? 1),
    canWrite: Boolean(o.canWrite ?? canWrite),
    updatedAt: o.updatedAt,
    updatedBy: o.updatedBy,
  };
}

/** Every workspace the caller sees (the server pages them by 200). */
export async function listWorkspaces(basePath: string): Promise<WorkspaceSummary[]> {
  const all: WorkspaceSummary[] = [];
  for (let offset = 0; ; offset += 200) {
    const page = await sessionFetchJson(`${base(basePath)}/v1/workspaces?limit=200&offset=${offset}`);
    const items: any[] = page?.workspaces ?? [];
    items.forEach((w) => all.push({
      id: String(w.id), name: String(w.name), organizationId: String(w.organizationId), organizationName: String(w.organizationName ?? ''),
    }));
    if (items.length < 200) return all;
  }
}

export async function listDashboards(basePath: string, workspaceId: string): Promise<{ dashboards: DashboardSummary[]; canWrite: boolean }> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects?type=${OBJECT_TYPE}`, 'GET');
  if (r.status !== 200) throw failure(r);
  const canWrite = Boolean(r.body?.canWrite);
  const dashboards = (r.body?.objects ?? []).map((o: any) => summary(o, canWrite));
  dashboards.sort((a: DashboardSummary, b: DashboardSummary) => a.name.localeCompare(b.name));
  return { dashboards, canWrite };
}

export async function getDashboard(basePath: string, id: string): Promise<{ dashboard: Dashboard; warning?: string }> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(id)}`, 'GET');
  if (r.status !== 200) throw failure(r);
  if (r.body?.type !== OBJECT_TYPE) throw new Error('This object is not a dashboard');
  const { charts, settings, warning } = parseContent(r.body.encoding === 'utf8' ? r.body.content ?? '' : '');
  return { dashboard: { ...summary(r.body), charts, settings }, warning };
}

export async function createDashboard(
  basePath: string,
  workspaceId: string,
  name: string,
  content: { charts: ChartSpec[]; settings?: DashboardSettings } = { charts: [] },
): Promise<DashboardSummary> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects`, 'POST', {
    type: OBJECT_TYPE, name: name.trim(), contentType: 'application/json', content: serialize(content.charts, content.settings),
  });
  if (r.status !== 201) throw failure(r);
  return summary(r.body, true);
}

export type SaveResult = { ok: true; version: number } | { conflict: true } | { error: string };

export async function saveDashboard(
  basePath: string,
  d: Pick<Dashboard, 'id' | 'name' | 'version' | 'charts'> & { settings?: DashboardSettings },
): Promise<SaveResult> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(d.id)}`, 'PUT', {
    name: d.name.trim(), content: serialize(d.charts, d.settings), version: d.version,
  });
  if (r.status === 200) return { ok: true, version: Number(r.body?.version ?? d.version + 1) };
  if (r.status === 409) return { conflict: true };
  return { error: failure(r).message };
}

export async function deleteDashboard(basePath: string, id: string): Promise<void> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(id)}`, 'DELETE');
  if (r.status !== 204 && r.status !== 200) throw failure(r);
}

/** Headers of a chart's data requests: the session and the dashboard's workspace. */
export function dataHeaders(workspaceId: string): Record<string, string> {
  return { ...authHeaders(), [WORKSPACE_HEADER]: workspaceId };
}
