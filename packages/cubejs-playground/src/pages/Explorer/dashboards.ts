// Dashboards: workspace objects of type `dashboard` whose content is the
// JSON below. The server's RBAC decides who reads (`read_objects`) and who
// writes (`write_objects`) them; `canWrite` says which one the caller has.

import { authHeaders, onUnauthorized, WORKSPACE_HEADER } from '../../shared/auth';
import { sessionFetchJson } from '../../shared/helpers';

import {
  PALETTE_IDS, PaletteId, VISUAL_BY_ID, VISUAL_IDS, VisualId, WellId,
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

export type ChartFormat = {
  showTitle: boolean;
  legend: LegendPosition;
  labels: boolean;
  palette: PaletteId;
  smooth: boolean;
  grid: boolean;
  animate: boolean;
  gaugeMax: number | null;
};

export type Layout = { x: number; y: number; w: number; h: number };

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
};

export type DashboardSummary = Omit<Dashboard, 'charts'>;

export const defaultFormat = (): ChartFormat => ({
  showTitle: true, legend: 'bottom', labels: false, palette: 'bossa', smooth: true, grid: true, animate: true, gaugeMax: null,
});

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
    format: defaultFormat(),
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
  return { ...chart, visual, wells, title };
}

const isObject = (v: unknown): v is Record<string, any> => typeof v === 'object' && v !== null && !Array.isArray(v);
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []);
const int = (v: unknown, min: number, fallback: number) => (Number.isInteger(v) && (v as number) >= min ? (v as number) : fallback);

// Schema 1's chart types, as visuals.
const V1_VISUALS: Record<string, VisualId> = { bar: 'column', line: 'line', area: 'area', pie: 'donut', kpi: 'card', table: 'table' };

function parseFormat(raw: unknown, legacy?: Record<string, any>): ChartFormat {
  const f = isObject(raw) ? raw : {};
  const d = defaultFormat();
  return {
    showTitle: f.showTitle !== false,
    legend: LEGEND_POSITIONS.includes(f.legend) ? f.legend : (legacy && legacy.legend === false ? 'none' : d.legend),
    labels: f.labels === true,
    palette: PALETTE_IDS.includes(f.palette) ? f.palette : d.palette,
    smooth: f.smooth !== false,
    grid: f.grid !== false,
    animate: f.animate !== false,
    gaugeMax: typeof f.gaugeMax === 'number' && Number.isFinite(f.gaugeMax) ? f.gaugeMax : null,
  };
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
  };
}

/** The charts of stored content; anything unreadable comes back as a warning. */
export function parseContent(text: string): { charts: ChartSpec[]; warning?: string } {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return { charts: [], warning: 'The saved dashboard could not be read; it opens empty.' };
  }
  if (!isObject(raw) || !Array.isArray(raw.charts)) {
    return { charts: [], warning: 'The saved dashboard could not be read; it opens empty.' };
  }
  const charts = raw.charts.map(parseChart);
  const kept = charts.filter((c): c is ChartSpec => c != null);
  const ids = new Set<string>();
  kept.forEach((c, i) => {
    if (ids.has(c.id)) c.id = `${c.id}-${i}`;
    ids.add(c.id);
  });
  const warning = kept.length < charts.length ? `${charts.length - kept.length} chart(s) could not be read and were left out.` : undefined;
  return warning ? { charts: kept, warning } : { charts: kept };
}

export function serialize(charts: ChartSpec[]): string {
  return JSON.stringify({ schema: SCHEMA, charts });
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
  const { charts, warning } = parseContent(r.body.encoding === 'utf8' ? r.body.content ?? '' : '');
  return { dashboard: { ...summary(r.body), charts }, warning };
}

export async function createDashboard(basePath: string, workspaceId: string, name: string): Promise<DashboardSummary> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects`, 'POST', {
    type: OBJECT_TYPE, name: name.trim(), contentType: 'application/json', content: serialize([]),
  });
  if (r.status !== 201) throw failure(r);
  return summary(r.body, true);
}

export type SaveResult = { ok: true; version: number } | { conflict: true } | { error: string };

export async function saveDashboard(basePath: string, d: Pick<Dashboard, 'id' | 'name' | 'version' | 'charts'>): Promise<SaveResult> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(d.id)}`, 'PUT', {
    name: d.name.trim(), content: serialize(d.charts), version: d.version,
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
