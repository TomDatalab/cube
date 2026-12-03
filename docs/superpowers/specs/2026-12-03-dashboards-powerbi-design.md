# Dashboards in the Power BI way — design (short)

**Intent.** The Data Explorer dashboards should feel like Power BI: a canvas
of visual cards, a **Visualizations** pane with every recharts chart type, a
**Data** pane whose fields are dragged into a visual's wells, a **Format**
pane, and charts that animate like the recharts examples.

**Decided (user).** Upgrade the whole Playground to **recharts 3.11.0**
(released 2026-11-17); right-hand panes in the Power BI way, the chart ears
kept as shortcuts into them.

**Approaches.** Panes on the right (chosen) vs ears only (kept as
shortcuts); recharts 3 everywhere (chosen) vs v3 only for dashboards (two
copies in the bundle) vs staying on v2 (no Sunburst).

**Visual types** (from recharts.github.io/en-US/examples, one per distinct
chart, variants as Format options): line, area, stacked area, 100% stacked
area, range area, clustered column, stacked column, 100% stacked column,
clustered bar, stacked bar, 100% stacked bar, waterfall, population pyramid,
combo (columns + line), scatter, bubble, pie, donut, gauge (pie with
needle), radar, radial bar, treemap, sunburst, funnel, card (KPI), table.
Box plot, candlestick and timeline need pre-aggregated quartile/OHLC/range
data a cube rarely has: left out (my call).

**Wells** (what fields a visual takes):
- cartesian: Axis (1 dimension or the time dimension), Legend (1 dimension,
  pivots series), Values (measures); combo adds Line values; range area
  Low/High; pyramid Left/Right; waterfall one value.
- scatter: X, Y (measures), Details (dimension); bubble adds Size.
- pie, donut, funnel, radial bar: Category, Value. Treemap, sunburst:
  Group (1–2 dimensions, nested), Value. Radar: Axis, Values.
- gauge: Value, Target (optional measure; else Max in Format). Card: Value.
- table: Columns (any fields, in order).

**Storage.** Content schema 2: `chart.visual`, `chart.cube`, `chart.wells`
(`{ axis, legend, values, values2, size, details, columns }` lists of member
names), `chart.time` (granularity, date range for a time field in a well),
`chart.format`. Schema 1 dashboards migrate on open (measures → values,
first dimension or time → axis, other dimensions → legend).

**Format** (my call): title on/off and text; legend none/top/bottom/right;
data labels; palette (bossa, ocean, sunset, forest, mono); smooth lines;
gridlines; animation on/off (on by default, 900 ms ease-out, re-animates on
data change); gauge max.

**Look** (my call): grey canvas with dotted grid, white rounded visual cards
with soft shadow and a hover toolbar (duplicate, focus, remove), a ribbon-like
header; panes collapsible, 280 px, Power BI order Format/Build tabs over a
Visualizations icon grid, Data pane beside it.

**RBAC** unchanged: viewers see the canvas only (no panes, no ribbon edits).

## Coverage of recharts.github.io/en-US/examples (124 examples)

Each example is a visual type or a Format option of one:

- **Line (21):** line visual; dashed, vertical layout, second axis (biaxial),
  value min/max (specified domain), connect gaps, axis titles, X labels every
  one/tilted (axis interval, padding), reference lines (average/max/min/zero/
  target, auto zero line on negatives), markers dots/rings (customized dot),
  data labels (customized label), Sync (synchronized, different data), legend
  hover fade (animates opacity), zoom by dragging (highlight and zoom),
  several measures/legend split (multi series, compare two lines), Card trend
  (tiny), animation on data change (animated time series).
- **Area (12):** area, stacked, 100%, range area, connect gaps, curves (basis
  for cardinal), Sync, Card trend, color by sign (fill by value), easing and
  speed (custom animation).
- **Bar (28):** column/bar clustered, stacked, 100%; population pyramid,
  timeline, candlestick, box plot, waterfall, ranged column; triangle shape
  (custom shape), auto zero line (positive and negative), brush, min height,
  stack by sign, second axis, background, labels on a pill (label
  background), gradient and pattern fills, two fields on the X-axis (multi X
  axis), Card trend (tiny), animate when scrolled into view, target line.
- **Composed (7):** line and clustered column (line or area), vertical layout,
  axis titles, scatter best fit, range area with a line (banded), target
  reference line.
- **Scatter (9):** scatter, bubble (three dimensions), join the points, labels,
  legend groups, trend line.
- **Pie (10):** pie, donut, two-level pie, half circle (straight angle), grow
  on hover (custom active shape), slice labels, gap and corner radius,
  gauge with needle, nightingale, gradient fill.
- **Radar (3), RadialBar (3), Treemap (5), Sunburst (3):** radar with scale
  maximum; radial bar with legend click to focus, wind rose; treemap with
  nested details, custom tiles and gap; sunburst with palettes.
- **Tooltip, Legend, ResponsiveContainer, XAxis (11):** card or simple
  tooltip, legend position/icon/hover/click, every visual responsive, multiple
  X axes, tilted labels, tick interval.

Not taken (demo or interaction specifics with no dashboard meaning): custom
click events, preventing the context menu, dynamic z-index, the many-points
performance test, flexbox/grid containers, per-example custom animations of
ranged radar/area and animated bar width; mixed clustered+stacked bars,
ranged stacked bars and multiple Y axes on scatter (left for later).
