// Dashboards: workspace objects of type `dashboard` whose content is the
// JSON below. The server's RBAC decides who reads (`read_objects`) and who
// writes (`write_objects`) them; `canWrite` says which one the caller has.

import { authHeaders, onUnauthorized, WORKSPACE_HEADER } from '../../shared/auth';
import { sessionFetchJson } from '../../shared/helpers';

export const OBJECT_TYPE = 'dashboard';
export const SCHEMA = 1;
export const GRID_COLUMNS = 12;
export const QUERY_LIMIT = 1000;
export const PIE_SLICES = 12;

export const CHART_TYPES = ['bar', 'line', 'area', 'pie', 'kpi', 'table'] as const;
export type ChartType = (typeof CHART_TYPES)[number];

export const CHART_LABELS: Record<ChartType, string> = {
  bar: 'Bar',
  line: 'Line',
  area: 'Area',
  pie: 'Pie',
  kpi: 'KPI',
  table: 'Table',
};

// Default sizes in grid units (12 columns, rows of ROW_HEIGHT px).
export const DEFAULT_SIZE: Record<ChartType, { w: number; h: number }> = {
  bar: { w: 6, h: 8 },
  line: { w: 6, h: 8 },
  area: { w: 6, h: 8 },
  pie: { w: 4, h: 8 },
  kpi: { w: 3, h: 4 },
  table: { w: 6, h: 8 },
};

export const GRANULARITIES = ['day', 'week', 'month', 'quarter', 'year'] as const;
export type Granularity = (typeof GRANULARITIES)[number];

export const DATE_RANGES = ['Today', 'Last 7 days', 'Last 30 days', 'Last 12 months', 'This year', 'All time'] as const;
export type DateRange = (typeof DATE_RANGES)[number];

export type ChartQuery = {
  cube: string | null;
  measures: string[];
  dimensions: string[];
  timeDimension: { dimension: string; granularity: Granularity | null; dateRange: DateRange } | null;
  limit: number;
};

export type Layout = { x: number; y: number; w: number; h: number };

export type ChartSpec = {
  id: string;
  type: ChartType;
  title: string;
  layout: Layout;
  query: ChartQuery;
  options: { legend: boolean; stacked: boolean };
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

export const emptyQuery = (): ChartQuery => ({
  cube: null, measures: [], dimensions: [], timeDimension: null, limit: QUERY_LIMIT,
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

export function newChart(type: ChartType, at: Partial<Layout>, existing: ChartSpec[]): ChartSpec {
  const size = DEFAULT_SIZE[type];
  return {
    id: newChartId(existing),
    type,
    title: `New ${CHART_LABELS[type].toLowerCase()} chart`,
    layout: { x: at.x ?? 0, y: at.y ?? Infinity, w: at.w ?? size.w, h: at.h ?? size.h },
    query: emptyQuery(),
    options: { legend: true, stacked: false },
  };
}

const isObject = (v: unknown): v is Record<string, any> => typeof v === 'object' && v !== null && !Array.isArray(v);
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []);
const int = (v: unknown, min: number, fallback: number) => (Number.isInteger(v) && (v as number) >= min ? (v as number) : fallback);

function parseChart(raw: unknown, index: number): ChartSpec | null {
  if (!isObject(raw) || !CHART_TYPES.includes(raw.type)) {
    return null;
  }
  const size = DEFAULT_SIZE[raw.type as ChartType];
  const layout = isObject(raw.layout) ? raw.layout : {};
  const query = isObject(raw.query) ? raw.query : {};
  const time = isObject(query.timeDimension) && typeof query.timeDimension.dimension === 'string'
    ? {
      dimension: query.timeDimension.dimension,
      granularity: GRANULARITIES.includes(query.timeDimension.granularity) ? query.timeDimension.granularity : null,
      dateRange: DATE_RANGES.includes(query.timeDimension.dateRange) ? query.timeDimension.dateRange : 'All time',
    }
    : null;
  const options = isObject(raw.options) ? raw.options : {};
  return {
    id: typeof raw.id === 'string' && raw.id ? raw.id : `c${index}`,
    type: raw.type,
    title: typeof raw.title === 'string' ? raw.title : '',
    layout: {
      x: Math.min(int(layout.x, 0, 0), GRID_COLUMNS - 1),
      y: int(layout.y, 0, 0),
      w: Math.min(int(layout.w, 1, size.w), GRID_COLUMNS),
      h: int(layout.h, 1, size.h),
    },
    query: {
      cube: typeof query.cube === 'string' ? query.cube : null,
      measures: strings(query.measures),
      dimensions: strings(query.dimensions),
      timeDimension: time,
      limit: Math.min(int(query.limit, 1, QUERY_LIMIT), QUERY_LIMIT),
    },
    options: { legend: options.legend !== false, stacked: options.stacked === true },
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
    if (ids.has(c.id)) {
      c.id = `${c.id}-${i}`;
    }
    ids.add(c.id);
  });
  const warning = kept.length < charts.length ? `${charts.length - kept.length} chart(s) could not be read and were left out.` : undefined;
  return warning ? { charts: kept, warning } : { charts: kept };
}

export function serialize(charts: ChartSpec[]): string {
  return JSON.stringify({ schema: SCHEMA, charts });
}

/** The `/load` query of a chart, or null while it has nothing to ask. */
export function toCubeQuery(q: ChartQuery): Record<string, any> | null {
  const time = q.timeDimension;
  if (!q.measures.length && !q.dimensions.length && !(time && time.granularity)) {
    return null;
  }
  const query: Record<string, any> = { limit: Math.min(q.limit || QUERY_LIMIT, QUERY_LIMIT) };
  if (q.measures.length) query.measures = q.measures;
  if (q.dimensions.length) query.dimensions = q.dimensions;
  if (time) {
    const td: Record<string, any> = { dimension: time.dimension };
    if (time.granularity) td.granularity = time.granularity;
    if (time.dateRange !== 'All time') td.dateRange = time.dateRange;
    if (td.granularity || td.dateRange) {
      query.timeDimensions = [td];
      if (td.granularity) query.order = { [time.dimension]: 'asc' };
    }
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
