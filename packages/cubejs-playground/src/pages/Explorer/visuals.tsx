// The visuals the Visualizations pane offers (charts, maps and elements)
// and the wells each one takes.

import {
  ChartArea, ChartBar, ChartBarStacked, ChartColumn, ChartColumnIncreasing, ChartColumnStacked, ChartLine,
  ChartNoAxesCombined, ChartPie, ChartScatter, CircleDot, Donut, Funnel, Gauge, Hash, LayoutGrid, Radar, Sun, Table,
  Layers, ChartSpline, ChartBarBig, ChartGantt, ChartCandlestick, Flower2, CircleDashed, Compass, Type, ImageIcon,
  Map as MapIcon, MapPin, PanelsTopLeft, ListFilter, RectangleHorizontal, ChartBarDecreasing, ListTree, FolderTree, CalendarDays, CalendarRange, CalendarClock,
  SlidersHorizontal, TextSearch, Activity, ChartColumnBig, Waves, Sparkles, Footprints, Blend, ArrowLeftRight,
  CircleDot as Bubbles, Grid3x3, TrendingUp, BoxSelect,
  ListChecks, RotateCcw, ToggleRight,
} from 'lucide-react';
import { ReactNode } from 'react';

export const VISUAL_IDS = [
  'column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar',
  'line', 'area', 'stackedArea', 'percentArea', 'rangeArea',
  'combo', 'waterfall', 'pyramid', 'scatter', 'bubble',
  'pie', 'donut', 'gauge', 'radar', 'radialBar', 'treemap', 'sunburst', 'funnel',
  'rangeBar', 'timeline', 'candlestick', 'boxPlot', 'nightingale', 'twoLevelPie', 'windRose',
  'card', 'table', 'laneTimeline',
  // Big data: drawn on a canvas by uPlot, for hundreds of thousands of points.
  'bigLine', 'bigSpline', 'bigStepped', 'bigArea', 'bigStackedArea', 'bigBand', 'bigDualAxis',
  'bigScatter', 'bigBubble', 'bigColumn', 'bigStackedColumn', 'bigBar',
  'bigCandlestick', 'bigBoxPlot', 'bigHeatmap', 'bigSparkline',
  // Maps (mapcn, MapLibre).
  'filledMap', 'pointMap',
  // Elements: no data, laid out like the visuals. A panel stack holds panels of visuals.
  'text', 'image', 'panelStack',
  // Filters: their selection narrows the other visuals' queries.
  'slicerDropdown', 'slicerButtons', 'slicerTree', 'slicerTreeDropdown', 'slicerDate', 'slicerDateRange', 'slicerPeriod',
  'slicerSlider', 'slicerSearch', 'slicerBars', 'slicerList', 'slicerToggle', 'slicerReset',
] as const;
export type VisualId = (typeof VISUAL_IDS)[number];

export const WELL_IDS = [
  'axis', 'legend', 'values', 'values2', 'size', 'details', 'columns', 'line',
  'open', 'high', 'low', 'close', 'qmin', 'q1', 'median', 'q3', 'qmax', 'latitude', 'longitude',
  'route', 'order', 'mark', 'popup', 'icon', 'label', 'cluster',
  'group', 'groupDetails', 'lane', 'tags', 'start', 'end', 'status',
  'pathLatitude', 'pathLongitude', 'pathRoute', 'pathOrder',
  'subLatitude', 'subLongitude', 'subLabel', 'subIcon', 'subParent',
  'field', 'levels',
] as const;
export type WellId = (typeof WELL_IDS)[number];

export type WellSpec = {
  id: WellId;
  label: string;
  // What it takes: a measure, a dimension (time included) or either.
  accepts: 'measure' | 'dimension' | 'any';
  max?: number;
  required?: boolean;
};

export type VisualSpec = {
  id: VisualId;
  label: string;
  icon: ReactNode;
  wells: WellSpec[];
  size: { w: number; h: number };
};

// Two fields on the X-axis draw a second axis under the first (the Multiple X Axes example).
const AXIS: WellSpec = { id: 'axis', label: 'X-axis', accepts: 'dimension', max: 2 };
const LEGEND: WellSpec = { id: 'legend', label: 'Legend', accepts: 'dimension', max: 1 };
const VALUES: WellSpec = { id: 'values', label: 'Y-axis', accepts: 'measure', required: true };
const CATEGORY: WellSpec = { id: 'axis', label: 'Category', accepts: 'dimension', max: 1 };
const measure = (id: WellId, label: string, required = true): WellSpec => ({ id, label, accepts: 'measure', max: 1, required });
const VALUE: WellSpec = { id: 'values', label: 'Values', accepts: 'measure', max: 1, required: true };

// A filter's field, and a tree's levels from the top down.
const FIELD: WellSpec = { id: 'field', label: 'Field', accepts: 'dimension', max: 1, required: true };
const TIME_FIELD: WellSpec = { id: 'field', label: 'Date field', accepts: 'dimension', max: 1, required: true };
const LEVELS: WellSpec = { id: 'levels', label: 'Levels (top first)', accepts: 'dimension', required: true };
// The measure a list filter shows beside each value (a count, a sum).
const AMOUNT: WellSpec = { id: 'values', label: 'Amount (e.g. a count)', accepts: 'measure', max: 1 };

const cartesian = (yLabel = 'Y-axis', xLabel = 'X-axis'): WellSpec[] => [
  { ...AXIS, label: xLabel }, { ...VALUES, label: yLabel }, LEGEND,
];

const icon = (Icon: any, className?: string) => <Icon className={className} strokeWidth={1.75} />;

// The big data visuals' wells: any field, X one of them.
const BIG_X: WellSpec = { id: 'axis', label: 'X-axis', accepts: 'any', max: 1, required: true };
const BIG_Y: WellSpec = { id: 'values', label: 'Y-axis', accepts: 'any', required: true };
const big = (id: WellId, label: string): WellSpec => ({ id, label, accepts: 'any', max: 1, required: true });

export const VISUALS: VisualSpec[] = [
  { id: 'column', label: 'Clustered column chart', icon: icon(ChartColumn), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'stackedColumn', label: 'Stacked column chart', icon: icon(ChartColumnStacked), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'percentColumn', label: '100% stacked column chart', icon: icon(ChartColumnIncreasing), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'bar', label: 'Clustered bar chart', icon: icon(ChartBar), wells: cartesian('X-axis', 'Y-axis'), size: { w: 6, h: 8 } },
  { id: 'stackedBar', label: 'Stacked bar chart', icon: icon(ChartBarStacked), wells: cartesian('X-axis', 'Y-axis'), size: { w: 6, h: 8 } },
  { id: 'percentBar', label: '100% stacked bar chart', icon: icon(ChartBarBig), wells: cartesian('X-axis', 'Y-axis'), size: { w: 6, h: 8 } },
  { id: 'line', label: 'Line chart', icon: icon(ChartLine), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'area', label: 'Area chart', icon: icon(ChartArea), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'stackedArea', label: 'Stacked area chart', icon: icon(Layers), wells: cartesian(), size: { w: 6, h: 8 } },
  { id: 'percentArea', label: '100% stacked area chart', icon: icon(ChartSpline), wells: cartesian(), size: { w: 6, h: 8 } },
  {
    id: 'rangeArea',
    label: 'Range area chart',
    icon: icon(ChartArea, 'tw:opacity-70'),
    // A line well makes it the Banded Chart example.
    wells: [AXIS, { id: 'values', label: 'Low', accepts: 'measure', max: 1, required: true }, { id: 'values2', label: 'High', accepts: 'measure', max: 1, required: true }, measure('line', 'Line', false)],
    size: { w: 6, h: 8 },
  },
  {
    id: 'combo',
    label: 'Line and clustered column chart',
    icon: icon(ChartNoAxesCombined),
    wells: [AXIS, { id: 'values', label: 'Column y-axis', accepts: 'measure', required: true }, { id: 'values2', label: 'Line y-axis', accepts: 'measure' }],
    size: { w: 6, h: 8 },
  },
  { id: 'waterfall', label: 'Waterfall chart', icon: icon(ChartGantt), wells: [{ ...CATEGORY }, { ...VALUE, label: 'Y-axis' }], size: { w: 6, h: 8 } },
  {
    id: 'pyramid',
    label: 'Population pyramid',
    icon: icon(ChartBarStacked, 'tw:rotate-90'),
    wells: [{ ...AXIS, label: 'Y-axis' }, { id: 'values', label: 'Left', accepts: 'measure', max: 1, required: true }, { id: 'values2', label: 'Right', accepts: 'measure', max: 1, required: true }],
    size: { w: 6, h: 9 },
  },
  {
    id: 'scatter',
    label: 'Scatter chart',
    icon: icon(ChartScatter),
    wells: [{ id: 'values', label: 'X-axis', accepts: 'measure', max: 1, required: true }, { id: 'values2', label: 'Y-axis', accepts: 'measure', max: 1, required: true }, { id: 'details', label: 'Values (points)', accepts: 'dimension', max: 1 }, LEGEND],
    size: { w: 6, h: 8 },
  },
  {
    id: 'bubble',
    label: 'Bubble chart',
    icon: icon(CircleDot),
    wells: [{ id: 'values', label: 'X-axis', accepts: 'measure', max: 1, required: true }, { id: 'values2', label: 'Y-axis', accepts: 'measure', max: 1, required: true }, { id: 'size', label: 'Size', accepts: 'measure', max: 1 }, { id: 'details', label: 'Values (points)', accepts: 'dimension', max: 1 }, LEGEND],
    size: { w: 6, h: 8 },
  },
  { id: 'pie', label: 'Pie chart', icon: icon(ChartPie), wells: [{ ...CATEGORY, label: 'Legend' }, VALUE], size: { w: 4, h: 8 } },
  { id: 'donut', label: 'Donut chart', icon: icon(Donut), wells: [{ ...CATEGORY, label: 'Legend' }, VALUE], size: { w: 4, h: 8 } },
  { id: 'gauge', label: 'Gauge', icon: icon(Gauge), wells: [{ ...VALUE, label: 'Value' }, { id: 'values2', label: 'Target / maximum', accepts: 'measure', max: 1 }], size: { w: 4, h: 6 } },
  { id: 'radar', label: 'Radar chart', icon: icon(Radar), wells: [{ ...CATEGORY, label: 'Axis' }, { ...VALUES, label: 'Values' }, LEGEND], size: { w: 5, h: 8 } },
  { id: 'radialBar', label: 'Radial bar chart', icon: icon(Sun, 'tw:rotate-12'), wells: [CATEGORY, VALUE], size: { w: 4, h: 8 } },
  { id: 'treemap', label: 'Treemap', icon: icon(LayoutGrid), wells: [{ id: 'axis', label: 'Category', accepts: 'dimension', max: 1 }, { id: 'details', label: 'Details', accepts: 'dimension', max: 1 }, VALUE], size: { w: 6, h: 8 } },
  // Each field in Outer rings adds a ring, in order (the Bundle Size Sunburst example).
  { id: 'sunburst', label: 'Sunburst', icon: icon(Sun), wells: [{ id: 'axis', label: 'Inner ring', accepts: 'dimension', max: 1 }, { id: 'details', label: 'Outer rings', accepts: 'dimension' }, VALUE], size: { w: 5, h: 8 } },
  { id: 'funnel', label: 'Funnel', icon: icon(Funnel), wells: [CATEGORY, VALUE], size: { w: 5, h: 8 } },
  { id: 'rangeBar', label: 'Ranged column chart', icon: icon(ChartColumn, 'tw:opacity-70'), wells: [{ ...AXIS, max: 1 }, measure('low', 'Low'), measure('high', 'High')], size: { w: 6, h: 8 } },
  { id: 'timeline', label: 'Timeline', icon: icon(ChartGantt), wells: [{ ...CATEGORY, label: 'Task' }, measure('low', 'Start'), measure('high', 'End')], size: { w: 6, h: 8 } },
  {
    id: 'candlestick',
    label: 'Candlestick',
    icon: icon(ChartCandlestick),
    wells: [{ ...AXIS, max: 1 }, measure('open', 'Open'), measure('high', 'High'), measure('low', 'Low'), measure('close', 'Close')],
    size: { w: 6, h: 8 },
  },
  {
    id: 'boxPlot',
    label: 'Box plot',
    icon: icon(ChartCandlestick, 'tw:rotate-90'),
    wells: [{ ...AXIS, max: 1 }, measure('qmin', 'Minimum'), measure('q1', 'Lower quartile'), measure('median', 'Median'), measure('q3', 'Upper quartile'), measure('qmax', 'Maximum')],
    size: { w: 6, h: 8 },
  },
  { id: 'nightingale', label: 'Nightingale (rose) chart', icon: icon(Flower2), wells: [{ ...CATEGORY, label: 'Legend' }, VALUE], size: { w: 4, h: 8 } },
  { id: 'twoLevelPie', label: 'Two-level pie chart', icon: icon(CircleDashed), wells: [{ ...CATEGORY, label: 'Inner ring' }, { id: 'details', label: 'Outer ring', accepts: 'dimension', max: 1 }, VALUE], size: { w: 4, h: 8 } },
  { id: 'windRose', label: 'Wind rose', icon: icon(Compass), wells: [{ ...CATEGORY, label: 'Direction' }, { ...VALUES, label: 'Values' }, LEGEND], size: { w: 5, h: 8 } },
  // A Trend field draws the Tiny chart under the number.
  { id: 'card', label: 'Card', icon: icon(Hash), wells: [{ ...VALUE, label: 'Fields' }, { id: 'axis', label: 'Trend axis', accepts: 'dimension', max: 1 }], size: { w: 3, h: 4 } },
  { id: 'table', label: 'Table', icon: icon(Table), wells: [{ id: 'columns', label: 'Columns', accepts: 'any', required: true }], size: { w: 6, h: 8 } },
  // Bars over a day, a lane per row (e.g. interrogator) under its group (e.g. well): a Gantt.
  {
    id: 'laneTimeline',
    label: 'Lane timeline',
    icon: icon(ChartGantt, 'tw:text-primary'),
    wells: [
      { id: 'group', label: 'Group (e.g. well)', accepts: 'dimension', max: 1 },
      { id: 'groupDetails', label: 'Group details', accepts: 'dimension' },
      { id: 'lane', label: 'Lane (e.g. interrogator)', accepts: 'dimension', max: 1, required: true },
      { id: 'tags', label: 'Lane tags', accepts: 'dimension' },
      { id: 'start', label: 'Start', accepts: 'dimension', max: 1, required: true },
      { id: 'end', label: 'End', accepts: 'dimension', max: 1, required: true },
      { id: 'label', label: 'Bar label', accepts: 'dimension', max: 1 },
      { id: 'status', label: 'Status (bar style)', accepts: 'dimension', max: 1 },
    ],
    size: { w: 12, h: 16 },
  },
  // Big data (uPlot): one X-axis field and the fields each chart draws; plain fields give the
  // rows as they are, a measure groups them by X.
  ...([
    ['bigLine', 'Line', Activity, [BIG_Y]],
    ['bigSpline', 'Smooth line', ChartSpline, [BIG_Y]],
    ['bigStepped', 'Stepped line', Footprints, [BIG_Y]],
    ['bigArea', 'Area', Waves, [BIG_Y]],
    ['bigStackedArea', 'Stacked area', Layers, [BIG_Y]],
    ['bigBand', 'Band (low to high)', Blend, [big('low', 'Low'), big('high', 'High'), { ...BIG_Y, label: 'Line', required: false }]],
    ['bigDualAxis', 'Two Y-axes', ArrowLeftRight, [{ ...BIG_Y, label: 'Left Y-axis' }, { ...BIG_Y, id: 'values2', label: 'Right Y-axis' }]],
    ['bigScatter', 'Scatter', Sparkles, [BIG_Y]],
    ['bigBubble', 'Bubble', Bubbles, [{ ...BIG_Y, max: 1 }, big('size', 'Bubble size')]],
    ['bigColumn', 'Column', ChartColumnBig, [BIG_Y]],
    ['bigStackedColumn', 'Stacked column', ChartColumnStacked, [BIG_Y]],
    ['bigBar', 'Bar', ChartBarBig, [BIG_Y]],
    ['bigCandlestick', 'Candlestick', ChartCandlestick, [big('open', 'Open'), big('high', 'High'), big('low', 'Low'), big('close', 'Close')]],
    ['bigBoxPlot', 'Box plot', BoxSelect, [big('qmin', 'Minimum'), big('q1', 'Lower quartile'), big('median', 'Median'), big('q3', 'Upper quartile'), big('qmax', 'Maximum')]],
    ['bigHeatmap', 'Heat map', Grid3x3, [big('details', 'Y-axis'), { ...big('values', 'Color') }]],
    ['bigSparkline', 'Sparkline', TrendingUp, [BIG_Y]],
  ] as const).map(([id, label, Icon, wells]): VisualSpec => ({
    id,
    label: `Big data · ${label}`,
    icon: icon(Icon),
    wells: [BIG_X, ...wells],
    size: id === 'bigSparkline' ? { w: 4, h: 3 } : { w: 8, h: 9 },
  })),
  // Countries or Brazil's states colored by the value, matched by name, code or region.
  {
    id: 'filledMap',
    label: 'Filled map',
    icon: icon(MapIcon),
    wells: [{ id: 'axis', label: 'Location', accepts: 'dimension', max: 1, required: true }, VALUE],
    size: { w: 6, h: 9 },
  },
  // A circle per row at its latitude and longitude: sized by a measure, colored by a legend.
  {
    id: 'pointMap',
    label: 'Map',
    icon: icon(MapPin),
    wells: [
      { id: 'latitude', label: 'Latitude', accepts: 'any', max: 1, required: true },
      { id: 'longitude', label: 'Longitude', accepts: 'any', max: 1, required: true },
      { id: 'size', label: 'Bubble size', accepts: 'measure', max: 1 },
      LEGEND,
      { id: 'details', label: 'Tooltips', accepts: 'dimension', max: 1 },
      // An asset icon per point (FPSO, fixed platform, semi-submersible, onshore base, well) with
      // its label under it; points of one group join in a mark with their count when zoomed out.
      { id: 'icon', label: 'Icon (kind of asset)', accepts: 'dimension', max: 1 },
      { id: 'label', label: 'Label under the icon', accepts: 'dimension', max: 1 },
      { id: 'cluster', label: 'Group when zoomed out', accepts: 'dimension', max: 1 },
      // Points joined into a line per route, in order (Format › Draw).
      { id: 'route', label: 'Route', accepts: 'dimension', max: 1 },
      { id: 'order', label: 'Order along the route', accepts: 'any', max: 1 },
      // A point whose field has a value is a marker (e.g. a fault), its popup the fields below.
      { id: 'mark', label: 'Markers (when set)', accepts: 'any', max: 1 },
      { id: 'popup', label: 'Popup fields', accepts: 'any' },
      // A route layer under the points, from its own query (e.g. the cables under the events).
      { id: 'pathLatitude', label: 'Route layer · Latitude', accepts: 'any', max: 1 },
      { id: 'pathLongitude', label: 'Route layer · Longitude', accepts: 'any', max: 1 },
      { id: 'pathRoute', label: 'Route layer · Route', accepts: 'dimension', max: 1 },
      { id: 'pathOrder', label: 'Route layer · Order', accepts: 'any', max: 1 },
      // Secondary points from their own query (e.g. the wells of each unit), each linked to its
      // main point (the one whose label is its parent), shown when zoomed in or on a selection.
      { id: 'subLatitude', label: 'Secondary points · Latitude', accepts: 'any', max: 1 },
      { id: 'subLongitude', label: 'Secondary points · Longitude', accepts: 'any', max: 1 },
      { id: 'subLabel', label: 'Secondary points · Label', accepts: 'dimension', max: 1 },
      { id: 'subIcon', label: 'Secondary points · Icon', accepts: 'dimension', max: 1 },
      { id: 'subParent', label: 'Secondary points · Main point (its label)', accepts: 'dimension', max: 1 },
    ],
    size: { w: 6, h: 9 },
  },
  { id: 'text', label: 'Text box', icon: icon(Type), wells: [], size: { w: 4, h: 3 } },
  { id: 'image', label: 'Image', icon: icon(ImageIcon), wells: [], size: { w: 3, h: 4 } },
  { id: 'panelStack', label: 'Panel stack', icon: icon(PanelsTopLeft), wells: [], size: { w: 12, h: 14 } },
  { id: 'slicerDropdown', label: 'Filter · Dropdown', icon: icon(ListFilter), wells: [FIELD], size: { w: 3, h: 3 } },
  { id: 'slicerButtons', label: 'Filter · Buttons', icon: icon(RectangleHorizontal), wells: [FIELD, AMOUNT], size: { w: 6, h: 4 } },
  { id: 'slicerBars', label: 'Filter · Bars', icon: icon(ChartBarDecreasing), wells: [FIELD, { ...AMOUNT, required: true }], size: { w: 4, h: 7 } },
  { id: 'slicerTree', label: 'Filter · Tree', icon: icon(ListTree), wells: [LEVELS], size: { w: 3, h: 8 } },
  { id: 'slicerTreeDropdown', label: 'Filter · Tree dropdown', icon: icon(FolderTree), wells: [LEVELS], size: { w: 3, h: 3 } },
  { id: 'slicerDate', label: 'Filter · Date', icon: icon(CalendarDays), wells: [TIME_FIELD], size: { w: 3, h: 3 } },
  { id: 'slicerDateRange', label: 'Filter · Date range', icon: icon(CalendarRange), wells: [TIME_FIELD], size: { w: 4, h: 4 } },
  { id: 'slicerPeriod', label: 'Filter · Period', icon: icon(CalendarClock), wells: [TIME_FIELD], size: { w: 6, h: 4 } },
  { id: 'slicerSlider', label: 'Filter · Number range', icon: icon(SlidersHorizontal), wells: [FIELD], size: { w: 4, h: 3 } },
  { id: 'slicerSearch', label: 'Filter · Search', icon: icon(TextSearch), wells: [FIELD], size: { w: 3, h: 3 } },
  // Items with an icon, a title and a subtitle, under a search box (e.g. the units on a map).
  {
    id: 'slicerList',
    label: 'Filter · List',
    icon: icon(ListChecks),
    wells: [
      { ...FIELD, label: 'Title' },
      { id: 'details', label: 'Subtitle', accepts: 'dimension' },
      { id: 'icon', label: 'Icon (kind of asset)', accepts: 'dimension', max: 1 },
      AMOUNT,
    ],
    size: { w: 3, h: 14 },
  },
  // One button that turns a value of its field on and off (e.g. "Only HDF5 sets").
  { id: 'slicerToggle', label: 'Filter · Toggle', icon: icon(ToggleRight), wells: [FIELD], size: { w: 3, h: 2 } },
  // Clears every filter of the dashboard.
  { id: 'slicerReset', label: 'Filter · Clear all', icon: icon(RotateCcw), wells: [], size: { w: 2, h: 2 } },
];

export const VISUAL_BY_ID = Object.fromEntries(VISUALS.map((v) => [v.id, v])) as Record<VisualId, VisualSpec>;

export const PALETTE_IDS = ['bossa', 'ocean', 'sunset', 'forest', 'mono'] as const;
export type PaletteId = (typeof PALETTE_IDS)[number];

/** The big data visuals (uPlot), in their own tab of the Visualizations pane. */
export const BIG_VISUALS = new Set<VisualId>(VISUAL_IDS.filter((v) => v.startsWith('big')));
export const isBig = (v: VisualId) => BIG_VISUALS.has(v);

/** Text boxes and images: elements with no query. */
export const ELEMENTS = new Set<VisualId>(['text', 'image', 'panelStack']);
export const isElement = (v: VisualId) => ELEMENTS.has(v);

/** The filters (slicers): no query of their own to draw, a selection for the others. */
export const FILTERS = new Set<VisualId>(VISUAL_IDS.filter((v) => v.startsWith('slicer')));
export const isFilter = (v: VisualId) => FILTERS.has(v);
export const TREE_FILTERS = new Set<VisualId>(['slicerTree', 'slicerTreeDropdown']);
export const DATE_FILTERS = new Set<VisualId>(['slicerDate', 'slicerDateRange', 'slicerPeriod']);
export const LIST_FILTERS = new Set<VisualId>(['slicerDropdown', 'slicerButtons', 'slicerTree', 'slicerTreeDropdown', 'slicerBars', 'slicerList']);
