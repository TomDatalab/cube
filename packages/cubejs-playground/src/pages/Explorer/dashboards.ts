// Dashboards: workspace objects of type `dashboard` whose content is the
// JSON below. The server's RBAC decides who reads (`read_objects`) and who
// writes (`write_objects`) them; `canWrite` says which one the caller has.

import { authHeaders, onUnauthorized, WORKSPACE_HEADER } from '../../shared/auth';
import { sessionFetchJson } from '../../shared/helpers';

import {
  isBig, isElement, isFilter, PALETTE_IDS, PaletteId, VISUAL_BY_ID, VISUAL_IDS, VisualId, WellId,
} from './visuals';
import { Source, parseSource } from './sources';
import { parseOverlays } from './basemaps';

export const OBJECT_TYPE = 'dashboard';
export const SCHEMA = 2;
export const GRID_COLUMNS = 12;
export const QUERY_LIMIT = 1000;
// A point map draws its rows as one MapLibre layer: it takes as many as the server serves in one
// query (50,000 rows; more is refused).
export const MAP_QUERY_LIMIT = 50000;
// The big data visuals (uPlot) draw this many rows at most.
export const BIG_QUERY_LIMIT = 200000;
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
export const BASEMAPS = [
  'map', 'light', 'lightNoLabels', 'dark', 'darkNoLabels', 'voyager', 'voyagerNoLabels',
  'canvas', 'ocean', 'satellite', 'topo', 'none',
] as const;
export const MAP_REGIONS = ['auto', 'world', 'brazil'] as const;
export const MAP_DRAWS = ['points', 'routes', 'both'] as const;

// A visual's card: solid, see-through (over a map), or none (only its content).
export const CARD_STYLES = ['solid', 'translucent', 'none'] as const;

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
  // Maps: the basemap (CARTO tiles, or none: no internet needed), what a filled map covers,
  // points grouped into clusters, and the largest bubble's radius (px).
  basemap: (typeof BASEMAPS)[number];
  // A layers button on the map: its basemap and data layers, for whoever looks at it.
  mapLayerSwitch: boolean;
  // The layers laid over the basemap (see `MAP_OVERLAYS`), by key, at their opacity.
  mapOverlays: Record<string, number>;
  mapRegion: (typeof MAP_REGIONS)[number];
  clusters: boolean;
  bubbleMax: number;
  // A point map: points, routes (the points joined per route), or both; the routes' width; a popup
  // of the point's fields on click.
  mapDraw: (typeof MAP_DRAWS)[number];
  routeWidth: number;
  mapPopup: boolean;
  // The markers pulse (a halo that grows and fades).
  mapBlink: boolean;
  // The route layer as lines, or as outlines (closed, dashed, lightly filled: e.g. fields).
  pathStyle: 'line' | 'outline';
  // On a free canvas: the visual's place in the pile (higher in front) and its card.
  z: number;
  card: (typeof CARD_STYLES)[number];
  // Under this zoom the points of one group (Group well) are one mark with their count.
  clusterZoom: number;
  // The share of the map's width (%) other visuals lie over on its left (a free canvas): the
  // points are framed, and its buttons drawn, right of it.
  mapInsetLeft: number;
  // The zoom the secondary points show from (always, on a selection of a few main points).
  subZoom: number;
  // How filled the route layer's outlines are (0 to 100%), e.g. the areas of fields.
  outlineFill: number;
  // A Map / Satellite switch over the map's top left corner.
  mapQuickSwitch: boolean;
  // The latitude and longitude under the pointer, over the map's bottom left corner.
  mapCoords: boolean;
};

export type Layout = { x: number; y: number; w: number; h: number };

export const TEXT_SIZES = [12, 14, 16, 20, 24, 32, 40, 56, 64, 72, 96] as const;
// The system's own fonts (nothing to download on the LAN).
export const TEXT_FONTS = ['sans', 'serif', 'mono', 'condensed', 'rounded'] as const;
export const TEXT_CASES = ['none', 'upper', 'lower', 'capitalize'] as const;
export const TEXT_SPACINGS = ['tight', 'normal', 'wide', 'wider'] as const;
export const LINE_HEIGHTS = [1, 1.2, 1.5, 2] as const;
// A color as #rrggbb: nothing else reaches a style.
export const isHexColor = (v: unknown): v is string => typeof v === 'string' && /^#[0-9a-f]{6}$/i.test(v);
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
  font: (typeof TEXT_FONTS)[number];
  // Its own color (#rrggbb), over the tone; null: the tone.
  color: string | null;
  underline: boolean;
  strike: boolean;
  case: (typeof TEXT_CASES)[number];
  spacing: (typeof TEXT_SPACINGS)[number];
  lineHeight: (typeof LINE_HEIGHTS)[number];
  shadow: boolean;
  // The background's own color, when it has one; null: the theme's.
  backgroundColor: string | null;
  image: { src: string; name: string; mime: string } | null;
  alt: string;
  fit: (typeof IMAGE_FITS)[number];
  link: string;
};

export const defaultElement = (): ElementSpec => ({
  text: '', fontSize: 16, bold: false, italic: false, align: 'left', valign: 'top', tone: 'foreground', background: false,
  effect: 'none', speed: 'normal', direction: 'left',
  font: 'sans', color: null, underline: false, strike: false, case: 'none', spacing: 'normal', lineHeight: 1.2, shadow: false,
  backgroundColor: null,
  image: null, alt: '', fit: 'contain', link: '',
});

/** A data URL of an image type, split; null for anything else. */
export function parseDataUrl(src: unknown): { mime: string; base64: string } | null {
  if (typeof src !== 'string') return null;
  const m = /^data:(image\/(?:png|jpeg|gif|webp|svg\+xml));base64,([A-Za-z0-9+/=\s]+)$/.exec(src);
  return m ? { mime: m[1], base64: m[2].replace(/\s/g, '') } : null;
}

/** What a filter has chosen; which parts count depends on the filter. */
export type Selection = {
  // Dropdown, buttons.
  values?: string[];
  // Trees: the checked nodes, each the values from the top level down.
  paths?: string[][];
  // Date (from only), date range, number range.
  from?: string | null;
  to?: string | null;
  // Period.
  preset?: DateRange;
  // Search.
  text?: string;
};

export const ORIENTATIONS = ['horizontal', 'vertical'] as const;
// Buttons as separate chips, or joined in one segmented bar (each value with its amount below).
export const SLICER_STYLES = ['chips', 'segmented'] as const;

/** A filter's behavior: one value or many, its buttons' layout, an "All" choice, the selection
 * it opens with. */
export type SlicerSpec = {
  multi: boolean;
  orientation: (typeof ORIENTATIONS)[number];
  style: (typeof SLICER_STYLES)[number];
  // A date filter with previous / next day arrows and "Today".
  stepper: boolean;
  selectAll: boolean;
  defaults: Selection | null;
  // A visual that cannot join the field is filtered on its own field of the same name (e.g. every
  // cube's `bacia`); off by default, since a name can mean different things in different cubes.
  byName: boolean;
  // The visuals it narrows (ids); empty: every visual that joins its field.
  targets: string[];
  // A toggle filter: the value of its field it turns on.
  toggleValue: string;
};

export const defaultSlicer = (visual: VisualId): SlicerSpec => ({
  multi: !['slicerButtons', 'slicerList', 'slicerToggle'].includes(visual), orientation: 'horizontal', style: 'chips', stepper: false, selectAll: true, defaults: null, byName: false, targets: [], toggleValue: 'true',
});

// A panel stack (MicroStrategy): panels in the same place, one shown at a time, picked with
// a selector above (horizontal), beside (vertical) or none.
export const STACK_SELECTORS = ['horizontal', 'vertical', 'none'] as const;
export const PANEL_ICONS = ['none', 'map', 'gantt', 'calendar', 'server', 'layers', 'chart', 'table', 'list', 'home', 'gauge', 'settings'] as const;
// A canvas (the dashboard, or a panel of a stack) lays its visuals out in a grid that packs them
// up, or freely: they may lie over each other, in their order in the pile (format.z).
export const CANVAS_LAYOUTS = ['grid', 'free'] as const;
export type CanvasLayout = (typeof CANVAS_LAYOUTS)[number];
export type PanelSpec = { id: string; title: string; icon: (typeof PANEL_ICONS)[number]; layout?: CanvasLayout };
export type StackSpec = { panels: PanelSpec[]; selector: (typeof STACK_SELECTORS)[number]; active: string };
// Where a visual is: in a panel of a stack; none on the canvas.
export type ParentRef = { stack: string; panel: string };

let panelCounter = 0;
const newPanelId = (taken: { id: string }[]) => {
  const ids = new Set(taken.map((p) => p.id));
  let id: string;
  do {
    panelCounter += 1;
    id = `p${Date.now().toString(36)}${panelCounter}`;
  } while (ids.has(id));
  return id;
};

export function defaultStack(): StackSpec {
  const first = { id: newPanelId([]), title: 'Panel 1', icon: 'none' as const };
  const second = { id: newPanelId([first]), title: 'Panel 2', icon: 'none' as const };
  return { panels: [first, second], selector: 'horizontal', active: first.id };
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
  // Filters only.
  slicer?: SlicerSpec;
  // Panel stacks only.
  stack?: StackSpec;
  parent?: ParentRef;
};

export type Dashboard = {
  id: string;
  workspaceId: string;
  // The folder it is in; null at the workspace's root.
  folderId: string | null;
  name: string;
  version: number;
  // Per dashboard: the server's `write` on the object (its folder's, or the
  // workspace's `write_objects` at the root).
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
  basemap: 'map',
  mapLayerSwitch: true,
  mapOverlays: {},
  mapRegion: 'auto',
  clusters: false,
  bubbleMax: 24,
  mapDraw: 'points',
  routeWidth: 3,
  mapPopup: true,
  mapBlink: true,
  pathStyle: 'line',
  z: 0,
  card: 'solid',
  clusterZoom: 8,
  mapInsetLeft: 0,
  subZoom: 9,
  outlineFill: 8,
  mapQuickSwitch: false,
  mapCoords: false,
});

// `sources`: the connection tables and statements its visuals may read (sources.ts).
export type DashboardSettings = { sync: boolean; sources: Source[]; layout?: CanvasLayout };
export const defaultSettings = (): DashboardSettings => ({ sync: true, sources: [] });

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
    format: isElement(visual) || isFilter(visual) ? { ...defaultFormat(), showTitle: false } : defaultFormat(),
    ...(isElement(visual) ? { element: { ...defaultElement(), text: visual === 'text' ? 'Text' : '' } } : {}),
    ...(isFilter(visual) ? { slicer: defaultSlicer(visual) } : {}),
    ...(visual === 'panelStack' ? { stack: defaultStack(), format: { ...defaultFormat(), showTitle: false } } : {}),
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
    font: pick(e.font, TEXT_FONTS, d.font),
    color: isHexColor(e.color) ? e.color : null,
    underline: e.underline === true,
    strike: e.strike === true,
    case: pick(e.case, TEXT_CASES, d.case),
    spacing: pick(e.spacing, TEXT_SPACINGS, d.spacing),
    lineHeight: pick(e.lineHeight, LINE_HEIGHTS, d.lineHeight),
    shadow: e.shadow === true,
    backgroundColor: isHexColor(e.backgroundColor) ? e.backgroundColor : null,
    image: img,
    alt: typeof e.alt === 'string' ? e.alt : '',
    fit: pick(e.fit, IMAGE_FITS, d.fit),
    // Only web links: no javascript: or data: URLs behind a click.
    link: typeof e.link === 'string' && /^https?:\/\//i.test(e.link) ? e.link : '',
  };
}

function parseSelection(raw: unknown): Selection | null {
  if (!isObject(raw)) return null;
  const out: Selection = {};
  if (Array.isArray(raw.values)) out.values = strings(raw.values);
  if (Array.isArray(raw.paths)) out.paths = raw.paths.filter(Array.isArray).map(strings).filter((p: string[]) => p.length);
  if (typeof raw.from === 'string') out.from = raw.from;
  if (typeof raw.to === 'string') out.to = raw.to;
  if (DATE_RANGES.includes(raw.preset)) out.preset = raw.preset;
  if (typeof raw.text === 'string') out.text = raw.text;
  return Object.keys(out).length ? out : null;
}

function parseSlicer(raw: unknown, visual: VisualId): SlicerSpec {
  const d = defaultSlicer(visual);
  const e = isObject(raw) ? raw : {};
  return {
    multi: typeof e.multi === 'boolean' ? e.multi : d.multi,
    orientation: ORIENTATIONS.includes(e.orientation) ? e.orientation : d.orientation,
    style: SLICER_STYLES.includes(e.style) ? e.style : d.style,
    stepper: e.stepper === true,
    selectAll: typeof e.selectAll === 'boolean' ? e.selectAll : d.selectAll,
    defaults: parseSelection(e.defaults),
    byName: e.byName === true,
    targets: strings(e.targets),
    toggleValue: typeof e.toggleValue === 'string' && e.toggleValue ? e.toggleValue : d.toggleValue,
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
  if (isFilter(visual)) {
    // A tree's top level is a list's field, and back.
    if (!wells.field && chart.wells.levels?.length && spec.wells.some((w) => w.id === 'field')) wells.field = chart.wells.levels.slice(0, 1);
    if (!wells.levels && chart.wells.field?.length && spec.wells.some((w) => w.id === 'levels')) wells.levels = chart.wells.field;
    // A selection of another kind of filter means nothing here.
    next.slicer = { ...(chart.slicer ?? defaultSlicer(visual)), defaults: null };
  } else delete next.slicer;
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
  basemap: BASEMAPS,
  mapRegion: MAP_REGIONS,
  mapDraw: MAP_DRAWS,
  pathStyle: ['line', 'outline'],
  card: CARD_STYLES,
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
    if (key === 'mapOverlays') {
      out[key] = parseOverlays(v);
      return;
    }
    const allowed = ONE_OF[key];
    if (allowed) {
      if (allowed.includes(v)) out[key] = v;
    } else if (NULLABLE.has(key)) {
      out[key] = typeof v === 'number' && Number.isFinite(v) ? v : null;
    } else if (typeof d === 'boolean') {
      if (typeof v === 'boolean') out[key] = v;
    } else if (typeof d === 'number') {
      if (typeof v === 'number' && Number.isFinite(v) && v >= 0) out[key] = key === 'mapInsetLeft' ? Math.min(v, 60) : key === 'outlineFill' ? Math.min(v, 100) : v;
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
    ...(isFilter(visual) ? { slicer: parseSlicer(raw.slicer, visual) } : {}),
    ...(visual === 'panelStack' ? { stack: parseStack(raw.stack) } : {}),
    ...(isObject(raw.parent) && typeof raw.parent.stack === 'string' && typeof raw.parent.panel === 'string'
      ? { parent: { stack: raw.parent.stack, panel: raw.parent.panel } } : {}),
  };
}

function parseStack(raw: unknown): StackSpec {
  const e = isObject(raw) ? raw : {};
  const panels: PanelSpec[] = (Array.isArray(e.panels) ? e.panels : [])
    .filter((p: unknown): p is Record<string, any> => isObject(p) && typeof p.id === 'string' && p.id !== '')
    .map((p: Record<string, any>) => ({
      id: p.id,
      title: typeof p.title === 'string' ? p.title : 'Panel',
      icon: PANEL_ICONS.includes(p.icon) ? p.icon : 'none',
      layout: CANVAS_LAYOUTS.includes(p.layout) ? p.layout : 'grid',
    }));
  if (!panels.length) panels.push({ id: newPanelId([]), title: 'Panel 1', icon: 'none' });
  return {
    panels,
    selector: STACK_SELECTORS.includes(e.selector) ? e.selector : 'horizontal',
    active: panels.some((p) => p.id === e.active) ? e.active : panels[0].id,
  };
}

// ---- Panel stacks ----

const inPanel = (charts: ChartSpec[], c: ChartSpec) => {
  if (!c.parent) return false;
  const stack = charts.find((s) => s.id === c.parent!.stack && s.visual === 'panelStack');
  return Boolean(stack?.stack?.panels.some((p) => p.id === c.parent!.panel));
};

/** The visuals on the canvas itself: not in a panel (one whose stack or panel is gone shows here). */
export const topCharts = (charts: ChartSpec[]) => charts.filter((c) => !inPanel(charts, c));

/** The visuals in a panel of a stack. */
export const chartsIn = (charts: ChartSpec[], stack: string, panel: string) => charts.filter((c) => c.parent?.stack === stack && c.parent.panel === panel && inPanel(charts, c));

/** The ids of a visual and, for a stack, of everything in its panels (deep). */
function withDescendants(charts: ChartSpec[], id: string): Set<string> {
  const out = new Set([id]);
  let grew = true;
  while (grew) {
    grew = false;
    charts.forEach((c) => {
      if (c.parent && out.has(c.parent.stack) && !out.has(c.id)) {
        out.add(c.id);
        grew = true;
      }
    });
  }
  return out;
}

/** The charts without `gone`, and the filters no longer applying to them. */
function without(charts: ChartSpec[], gone: Set<string>): ChartSpec[] {
  return charts.filter((c) => !gone.has(c.id)).map((c) => (c.slicer?.targets.some((t) => gone.has(t))
    ? { ...c, slicer: { ...c.slicer, targets: c.slicer.targets.filter((t) => !gone.has(t)) } }
    : c));
}

/** Removes a visual; a stack goes with everything in its panels. */
export const removeWithChildren = (charts: ChartSpec[], id: string) => without(charts, withDescendants(charts, id));

/** A stack with one more panel, numbered after the others. */
export function addPanel(stack: ChartSpec): ChartSpec {
  const s = stack.stack ?? defaultStack();
  const panel: PanelSpec = { id: newPanelId(s.panels), title: `Panel ${s.panels.length + 1}`, icon: 'none' };
  return { ...stack, stack: { ...s, panels: [...s.panels, panel] } };
}

/** Removes a panel and its visuals; the stack shows another. A stack keeps at least one panel. */
export function removePanel(charts: ChartSpec[], stackId: string, panelId: string): ChartSpec[] {
  const stack = charts.find((c) => c.id === stackId);
  const s = stack?.stack;
  if (!s || s.panels.length <= 1 || !s.panels.some((p) => p.id === panelId)) return charts;
  const gone = new Set<string>();
  charts.filter((c) => c.parent?.stack === stackId && c.parent.panel === panelId).forEach((c) => withDescendants(charts, c.id).forEach((x) => gone.add(x)));
  const panels = s.panels.filter((p) => p.id !== panelId);
  const active = s.active === panelId ? panels[Math.max(0, s.panels.findIndex((p) => p.id === panelId) - 1)].id : s.active;
  return without(charts, gone).map((c) => (c.id === stackId ? { ...c, stack: { ...s, panels, active } } : c));
}

/** A stack with one panel's title or icon changed. */
export function updatePanel(stack: ChartSpec, panelId: string, patch: Partial<Omit<PanelSpec, 'id'>>): ChartSpec {
  const s = stack.stack ?? defaultStack();
  return { ...stack, stack: { ...s, panels: s.panels.map((p) => (p.id === panelId ? { ...p, ...patch } : p)) } };
}

/** A stack with one panel moved up (-1) or down (1); a panel at an end stays. */
export function shiftPanel(stack: ChartSpec, panelId: string, by: -1 | 1): ChartSpec {
  const s = stack.stack ?? defaultStack();
  const i = s.panels.findIndex((p) => p.id === panelId);
  const j = i + by;
  if (i < 0 || j < 0 || j >= s.panels.length) return stack;
  const panels = [...s.panels];
  [panels[i], panels[j]] = [panels[j], panels[i]];
  return { ...stack, stack: { ...s, panels } };
}

/** Where a visual can go: the canvas, then every panel of every stack that is not the visual
 * itself or inside it. */
export function containerOptions(charts: ChartSpec[], id: string): { value: string; label: string; ref: ParentRef | null }[] {
  const mine = withDescendants(charts, id);
  const out: { value: string; label: string; ref: ParentRef | null }[] = [{ value: '', label: 'Canvas', ref: null }];
  charts.filter((c) => c.visual === 'panelStack' && c.stack && !mine.has(c.id)).forEach((c) => {
    c.stack!.panels.forEach((p) => out.push({
      value: `${c.id}/${p.id}`, label: `${c.title || 'Panel stack'} › ${p.title}`, ref: { stack: c.id, panel: p.id },
    }));
  });
  return out;
}

/** Moves a visual into a panel (at its bottom) or, with null, onto the canvas. A stack never goes
 * into itself or into a stack inside it. */
export function moveToPanel(charts: ChartSpec[], id: string, to: ParentRef | null): ChartSpec[] {
  const chart = charts.find((c) => c.id === id);
  if (!chart) return charts;
  if (to && withDescendants(charts, id).has(to.stack)) return charts;
  const siblings = to ? chartsIn(charts, to.stack, to.panel) : topCharts(charts);
  const bottom = siblings.filter((c) => c.id !== id).reduce((m, c) => Math.max(m, c.layout.y + c.layout.h), 0);
  return charts.map((c) => {
    if (c.id !== id) return c;
    const { parent, ...rest } = c;
    return { ...rest, ...(to ? { parent: to } : {}), layout: { ...c.layout, x: 0, y: bottom } };
  });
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
  const rawSources: unknown[] = isObject(raw.settings) && Array.isArray(raw.settings.sources) ? raw.settings.sources : [];
  const sources = rawSources.map(parseSource).filter((x): x is Source => x != null);
  const settings: DashboardSettings = {
    sync: !(isObject(raw.settings) && raw.settings.sync === false),
    sources,
    layout: isObject(raw.settings) && CANVAS_LAYOUTS.includes(raw.settings.layout) ? raw.settings.layout : 'grid',
  };
  const charts = raw.charts.map(parseChart);
  const kept = charts.filter((c): c is ChartSpec => c != null);
  const ids = new Set<string>();
  kept.forEach((c, i) => {
    if (ids.has(c.id)) c.id = `${c.id}-${i}`;
    ids.add(c.id);
  });
  const lost = [
    kept.length < charts.length ? `${charts.length - kept.length} chart(s) could not be read and were left out.` : '',
    sources.length < rawSources.length ? `${rawSources.length - sources.length} data source(s) could not be read and were left out.` : '',
  ].filter(Boolean);
  const warning = lost.length ? lost.join(' ') : undefined;
  return warning ? { charts: kept, settings, warning } : { charts: kept, settings };
}

export function serialize(charts: ChartSpec[], settings?: DashboardSettings): string {
  return JSON.stringify(settings ? { schema: SCHEMA, settings, charts } : { schema: SCHEMA, charts });
}

export type MemberKind = 'measure' | 'dimension' | 'time';

// A field in a text box's text: `{Cube.member}`.
const TEXT_FIELD = /\{([A-Za-z_]\w*(?:\.\w+)+)\}/g;

/** The fields a text box's text names, in order, once each. */
export function textFields(text: string): string[] {
  return [...new Set([...text.matchAll(TEXT_FIELD)].map((m) => m[1]))];
}

/** The text with each field's value in its place: … until it arrives, — when there is none. */
export function fillText(text: string, values: Map<string, string | null>): string {
  return text.replace(TEXT_FIELD, (_all, field: string) => {
    if (!values.has(field)) return '…';
    return values.get(field) ?? '—';
  });
}

/** A text box's queries: its measures' totals together, and each dimension's values (the first
 * ten, ordered), all in the box's period. Fields the model does not know are left out. */
export function textQueries(
  chart: ChartSpec, kindOf: (field: string) => MemberKind | undefined,
): { fields: string[]; query: Record<string, any> }[] {
  const fields = textFields(chart.element?.text ?? '');
  const range = chart.time.filter && chart.time.dateRange !== 'All time'
    ? { timeDimensions: [{ dimension: chart.time.filter, dateRange: chart.time.dateRange }] }
    : {};
  const measures = fields.filter((f) => kindOf(f) === 'measure');
  const dimensions = fields.filter((f) => kindOf(f) === 'dimension' || kindOf(f) === 'time');
  return [
    ...(measures.length ? [{ fields: measures, query: { measures, limit: 1, ...range } }] : []),
    ...dimensions.map((d) => ({ fields: [d], query: { dimensions: [d], limit: TEXT_VALUES + 1, order: { [d]: 'asc' }, ...range } })),
  ];
}

/** How many of a dimension's values a text box lists. */
export const TEXT_VALUES = 10;

/** Every field the chart's wells hold, in well order, once each (a text box's, in its text). */
export function chartFields(chart: ChartSpec): string[] {
  if (chart.visual === 'text') return textFields(chart.element?.text ?? '');
  const seen = new Set<string>();
  VISUAL_BY_ID[chart.visual].wells.forEach((w) => (chart.wells[w.id] ?? []).forEach((f) => seen.add(f)));
  return [...seen];
}

/** The row key of a field in `/load` answers: a time field carries its granularity. */
export const rowKey = (field: string, kind: MemberKind | undefined, chart: ChartSpec) => (
  kind === 'time' ? `${field}.${chart.time.granularity}` : field
);

// A point map's route layer: its own query, not the chart's.
export const PATH_WELLS = ['pathLatitude', 'pathLongitude', 'pathRoute', 'pathOrder'] as const;
// A point map's secondary points: their own query too.
export const SUB_WELLS = ['subLatitude', 'subLongitude', 'subLabel', 'subIcon', 'subParent'] as const;

/** The query of a point map's secondary points, or null until their latitude and longitude are set. */
export function subQuery(chart: ChartSpec, kindOf: (field: string) => MemberKind | undefined): Record<string, any> | null {
  if (chart.visual !== 'pointMap') return null;
  const [lat, lng] = [chart.wells.subLatitude?.[0], chart.wells.subLongitude?.[0]];
  if (!lat || !lng) return null;
  const fields = [...new Set(SUB_WELLS.flatMap((w) => chart.wells[w] ?? []))];
  const dimensions = fields.filter((f) => kindOf(f) !== 'measure');
  const measures = fields.filter((f) => kindOf(f) === 'measure');
  return { ...(measures.length ? { measures } : {}), dimensions, limit: MAP_QUERY_LIMIT };
}

/** The query of a point map's route layer (the points of each route, in order), or null until
 * its latitude, longitude and route are set. It ignores the chart's period: the paths are fixed. */
export function pathQuery(chart: ChartSpec, kindOf: (field: string) => MemberKind | undefined): Record<string, any> | null {
  if (chart.visual !== 'pointMap') return null;
  const [lat, lng, route, order] = PATH_WELLS.map((w) => chart.wells[w]?.[0]);
  if (!lat || !lng || !route) return null;
  const fields = [lat, lng, route, ...(order ? [order] : [])];
  const dimensions = fields.filter((f) => kindOf(f) !== 'measure');
  const measures = fields.filter((f) => kindOf(f) === 'measure');
  return { ...(measures.length ? { measures } : {}), dimensions, limit: MAP_QUERY_LIMIT };
}

/** The chart's `/load` query, or null while a required well is empty. */
export function toCubeQuery(chart: ChartSpec, kindOf: (field: string) => MemberKind | undefined): Record<string, any> | null {
  if (isElement(chart.visual) || isFilter(chart.visual)) return null;
  const spec = VISUAL_BY_ID[chart.visual];
  if (spec.wells.some((w) => w.required && !(chart.wells[w.id] ?? []).length)) return null;
  // The route layer's fields go in a query of their own (pathQuery).
  const apart: readonly string[] = [...PATH_WELLS, ...SUB_WELLS];
  const layer = new Set(apart.flatMap((w) => chart.wells[w as keyof ChartSpec['wells']] ?? []));
  const own = new Set(spec.wells.filter((w) => !apart.includes(w.id)).flatMap((w) => chart.wells[w.id] ?? []));
  const fields = chartFields(chart).filter((f) => own.has(f) || !layer.has(f));
  if (!fields.length) return null;
  const measures = fields.filter((f) => kindOf(f) === 'measure');
  const dimensions = fields.filter((f) => kindOf(f) === 'dimension');
  const times = fields.filter((f) => kindOf(f) === 'time');
  const big = isBig(chart.visual);
  const query: Record<string, any> = { limit: big ? BIG_QUERY_LIMIT : chart.visual === 'pointMap' ? MAP_QUERY_LIMIT : QUERY_LIMIT };
  if (measures.length) query.measures = measures;
  if (dimensions.length) query.dimensions = dimensions;
  const range = chart.time.dateRange !== 'All time' ? { dateRange: chart.time.dateRange } : {};
  // A lane timeline draws its start and end as they are: plain dimensions, in order of start.
  if (chart.visual === 'laneTimeline') {
    if (times.length) query.dimensions = [...dimensions, ...times];
    const start = chart.wells.start?.[0];
    if (start) query.order = { [start]: 'asc' };
    return query;
  }
  if (times.length) {
    query.timeDimensions = times.map((t, i) => ({ dimension: t, granularity: chart.time.granularity, ...(i === 0 ? range : {}) }));
    query.order = { [times[0]]: 'asc' };
  } else {
    if (chart.time.filter && range.dateRange) query.timeDimensions = [{ dimension: chart.time.filter, ...range }];
    if (measures.length && !['table', 'card', 'scatter', 'bubble'].includes(chart.visual)) query.order = { [measures[0]]: 'desc' };
  }
  // uPlot draws X in order: the rows come in X-axis order.
  const x = chart.wells.axis?.[0];
  if (big && x) query.order = { [x]: 'asc' };
  return query;
}

// ---- API ----

export type WorkspaceSummary = { id: string; name: string; organizationId: string; organizationName: string };

export const base = (basePath: string) => basePath.replace(/\/$/, '');

export async function send(url: string, method: string, body?: unknown): Promise<{ status: number; body: any }> {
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

// The server's message, and its status (e.g. 404 from a server without folders).
export const failure = (r: { status: number; body: any }) => Object.assign(new Error(r.body?.error || `HTTP ${r.status}`), { status: r.status });

export function summary(o: any, canWrite?: boolean): DashboardSummary {
  return {
    id: String(o.id),
    workspaceId: String(o.workspaceId),
    folderId: o.folderId ? String(o.folderId) : null,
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
  return listObjects(basePath, workspaceId, OBJECT_TYPE);
}

/** The objects of one type of a workspace the caller reads (as `dashboards`, the page's listing shape). */
export async function listObjects(
  basePath: string,
  workspaceId: string,
  type: string,
): Promise<{ dashboards: DashboardSummary[]; canWrite: boolean }> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects?type=${encodeURIComponent(type)}`, 'GET');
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
  folderId: string | null = null,
): Promise<DashboardSummary> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects`, 'POST', {
    type: OBJECT_TYPE,
    name: name.trim(),
    contentType: 'application/json',
    content: serialize(content.charts, content.settings),
    ...(folderId ? { folderId } : {}),
  });
  if (r.status !== 201) throw failure(r);
  return summary(r.body, true);
}

/** A new object of `type` with JSON `content`, at the workspace's root or in a folder. */
export async function createObject(
  basePath: string,
  workspaceId: string,
  type: string,
  name: string,
  content: string,
  folderId: string | null = null,
): Promise<DashboardSummary> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/objects`, 'POST', {
    type,
    name: name.trim(),
    contentType: 'application/json',
    content,
    ...(folderId ? { folderId } : {}),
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

// ---- Folders ----

/** A folder of a workspace's dashboards, as the caller reads it. */
export type Folder = {
  id: string;
  workspaceId: string;
  // Its parent folder; null at the workspace's root. A parent the caller
  // cannot read still comes as its id (the tree then shows the folder at the top).
  parentId: string | null;
  name: string;
  // Only its rules' members (and the workspace's managers) see a restricted folder.
  restricted: boolean;
  // `write` on the folder: rename it, create dashboards and subfolders in it.
  canWrite: boolean;
  // `manage` on the folder: restrict or open it, its rules, delete it.
  canManage: boolean;
  createdAt?: string;
  createdBy?: string;
};

function folder(f: any): Folder {
  return {
    id: String(f.id),
    workspaceId: String(f.workspaceId),
    parentId: f.parentId ? String(f.parentId) : null,
    name: String(f.name ?? ''),
    restricted: Boolean(f.restricted),
    canWrite: Boolean(f.canWrite),
    canManage: Boolean(f.canManage),
    createdAt: f.createdAt,
    createdBy: f.createdBy,
  };
}

/** The folders of a workspace the caller reads: those holding objects of `kind` (each page has its own), or all. */
export async function listFolders(basePath: string, workspaceId: string, kind?: string): Promise<Folder[]> {
  const query = kind ? `?kind=${encodeURIComponent(kind)}` : '';
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/folders${query}`, 'GET');
  if (r.status !== 200) throw failure(r);
  return (r.body?.folders ?? []).map(folder);
}

export async function createFolder(
  basePath: string,
  workspaceId: string,
  f: { name: string; parentId?: string | null; restricted?: boolean; kind?: string },
): Promise<Folder> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/folders`, 'POST', {
    name: f.name.trim(),
    ...(f.parentId ? { parentId: f.parentId } : {}),
    ...(f.restricted !== undefined ? { restricted: f.restricted } : {}),
    ...(f.kind ? { kind: f.kind } : {}),
  });
  if (r.status !== 201) throw failure(r);
  return folder(r.body);
}

/** Renames (`write`), restricts or opens (`manage`), or moves (`parentId`, null = the root) a folder. */
export async function updateFolder(
  basePath: string,
  id: string,
  patch: { name?: string; parentId?: string | null; restricted?: boolean },
): Promise<Folder> {
  const body = patch.name === undefined ? patch : { ...patch, name: patch.name.trim() };
  const r = await send(`${base(basePath)}/v1/folders/${encodeURIComponent(id)}`, 'PATCH', body);
  if (r.status !== 200) throw failure(r);
  return folder(r.body);
}

/** Deletes an empty folder (409 while it holds subfolders or objects). */
export async function deleteFolder(basePath: string, id: string): Promise<void> {
  const r = await send(`${base(basePath)}/v1/folders/${encodeURIComponent(id)}`, 'DELETE');
  if (r.status !== 204 && r.status !== 200) throw failure(r);
}

/** Moves a dashboard into a folder of its workspace, or (null) to the root. */
export async function moveDashboard(basePath: string, id: string, folderId: string | null): Promise<DashboardSummary> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(id)}/folder`, 'PUT', { folderId });
  if (r.status !== 200) throw failure(r);
  return summary(r.body);
}

/** Headers of a chart's data requests: the session and the dashboard's workspace. */
export function dataHeaders(workspaceId: string): Record<string, string> {
  return { ...authHeaders(), [WORKSPACE_HEADER]: workspaceId };
}

// ---- Free canvases ----

/** How the grid behaves on a canvas: a grid packs the visuals up; a free one lets them overlap. */
export function gridBehavior(layout: CanvasLayout): { compactType: 'vertical' | null; allowOverlap: boolean } {
  return layout === 'free' ? { compactType: null, allowOverlap: true } : { compactType: 'vertical', allowOverlap: false };
}

/** Where a card sits in the pile (on a free canvas only) and its background. */
export function cardLook(format: ChartFormat, free: boolean): { zIndex: number | undefined; background: ChartFormat['card'] } {
  return { zIndex: free ? format.z : undefined, background: format.card };
}

const sameCanvas = (a: ChartSpec, b: ChartSpec) => (a.parent?.stack ?? '') === (b.parent?.stack ?? '') && (a.parent?.panel ?? '') === (b.parent?.panel ?? '');
const withZ = (c: ChartSpec, z: number): ChartSpec => ({ ...c, format: { ...c.format, z } });

/** The visual in front of the others on its own canvas. */
export function bringToFront(charts: ChartSpec[], id: string): ChartSpec[] {
  const me = charts.find((c) => c.id === id);
  if (!me) return charts;
  const top = Math.max(0, ...charts.filter((c) => c.id !== id && sameCanvas(c, me)).map((c) => c.format.z));
  return charts.map((c) => (c.id === id ? withZ(c, top + 1) : c));
}

/** The visual behind the others on its own canvas (the others move up one). */
export function sendToBack(charts: ChartSpec[], id: string): ChartSpec[] {
  const me = charts.find((c) => c.id === id);
  if (!me) return charts;
  return charts.map((c) => {
    if (c.id === id) return withZ(c, 0);
    return sameCanvas(c, me) ? withZ(c, c.format.z + 1) : c;
  });
}

// ---- A dashboard on the whole screen ----

/** The rows the canvas's own visuals take (visuals inside a stack are inside its rows). */
export function layoutRows(charts: ChartSpec[]): number {
  return charts.filter((c) => !c.parent).reduce((rows, c) => Math.max(rows, c.layout.y + c.layout.h), 0);
}

/** The row height that fills `height` with `rows` rows and their `margin` gaps: never under
 * half `base`, the usual one (the screen then scrolls), nor over three times it. */
export function fitRowHeight(rows: number, height: number, margin: number, base: number): number {
  if (rows <= 0) return base;
  const fit = (height - margin * (rows + 1)) / rows;
  return Math.min(base * 3, Math.max(base / 2, fit));
}
