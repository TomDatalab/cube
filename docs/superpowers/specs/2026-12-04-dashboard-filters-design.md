# Dashboard filters (slicers)

## Intent

Filters that sit on the dashboard canvas like any visual — dragged from the Visualizations pane,
moved and resized on the grid — and narrow the data of the other visuals. The user asked for:
dropdown list, buttons (horizontal and vertical), tree with checkboxes, tree with level selection in
a dropdown, date, date range, slider, "and others you find useful". The user handed over the how
("pode seguir direto com uma proposta").

## Goals

- Nine filter visuals in a "Filters" group of the Visualizations pane:
  | Visual | Field well | Selection |
  |---|---|---|
  | Dropdown | Field (dimension) | one or many values, with a search box |
  | Buttons | Field (dimension) | one or many; Format › Layout: horizontal or vertical |
  | Tree | Levels (dimensions, in order) | checkboxes; a parent checks its children |
  | Tree dropdown | Levels | compact button that opens the tree, with a "Level" select that picks the level shown/selected |
  | Date | Field (time) | one day |
  | Date range | Field (time) | from / to |
  | Period (extra) | Field (time) | Today · Last 7 days · Last 30 days · Last 12 months · This year · All time |
  | Slider (extra) | Field (number dimension) | min–max range, bounds from the data |
  | Search (extra) | Field (dimension) | text contained in the value |
- A selection reaches every visual on the dashboard whose fields can join the filter's field: same
  cube, or cubes in the same `connectedComponent` of `/v1/meta`. Visuals out of reach are unchanged;
  the filter says in Build how many it does not reach.
- Filters narrow each other: a filter's options come from a query with the other filters applied.
- Each filter has a clear (×) button. The selection lives in the page (not saved); Format › Default
  "Use current selection" stores it in the dashboard as the selection it opens with.
- Text boxes with `{Cube.field}` and a point map's route layer are filtered too.
- "Applies to" (Build pane of a filter): the visuals it narrows, dropped there from the canvas by
  their title or the filter icon on their toolbar (an HTML drag of its own type, which the grid
  ignores: no visual moves), or picked from a list. Empty: every visual that joins its field. The
  selected filter's visuals get a dashed outline; removing a visual removes it from the lists.
- "Same-named fields" (Format › Reach, off by default): a visual that cannot join the field is
  filtered on its own field of the same name.

## Non-goals

- Server changes: everything is Cube query `filters`, built in the Playground.
- Filtering by measures (HAVING).
- Cross-filtering by clicking on charts.

## Constraints

- Plain HTTP on the LAN: no secure-context APIs.
- No new dependencies: native `<input type="date">`, two range inputs for the slider, existing
  popover/checkbox components.

## Approaches

1. **Filters as visuals on the grid, applied client-side to each visual's query (chosen).** Fits
   "arrastar em tela": they get layout, drag, resize, copy and delete for free, and Build wells for
   their field. The page keeps the selections in a React context; `useChartRows` merges the reachable
   ones into the query's `filters`.
2. A fixed filter bar above the canvas: not draggable, against the request.
3. Dashboard filters stored and applied by the server: needs a new API for no gain, since the
   Playground already builds the queries.

## Design

- `visuals.tsx`: `FILTER_VISUALS` (`slicerDropdown`, `slicerButtons`, `slicerTree`, `slicerTreeDropdown`,
  `slicerDate`, `slicerDateRange`, `slicerPeriod`, `slicerSlider`, `slicerSearch`); wells `field`
  (max 1) and `levels`. `isFilter(v)`.
- `dashboards.ts`: `ChartSpec.slicer?: SlicerSpec` = `{ multi, orientation, selectAll, defaults }`;
  parse/serialize; `toCubeQuery` returns null for filters.
- `filters.ts` (pure, tested): `Selection`, `selectionFilters(chart, selection, kind)` → Cube filters
  (`equals`, tree → `or` of per-parent `and`, `inDateRange` with absolute local dates, `gte`/`lte`,
  `contains`), `reaches(filter, chart, cubes)`, `withFilters(query, filters)`, `optionsQuery(...)`,
  `periodRange(preset, today)`.
- `FilterContext` in the editor: selections by filter id, seeded from `defaults`.
- `slicers.tsx`: the nine components, sized to their grid cell.
- `meta.ts`: keep `connectedComponent`.

## Left to the builder

Exact styling, option limits (500 values), empty and loading states.
