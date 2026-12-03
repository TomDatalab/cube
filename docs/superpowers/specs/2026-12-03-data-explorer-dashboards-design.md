# Data Explorer · Dashboards — design

## Intent

Users build their own dashboards in the Playground: name one, drag chart
types from a palette onto a grid, point each chart at a cube of the
organization (measures, dimensions, time) through tabs on the chart's edge
("ears"), see the data load, and save. Practical first: drag'n'drop, few
clicks, no code.

## Goals

- A **DATA EXPLORER** sidebar section built like ADMINISTRATION: the divider
  opens and closes it, closed by default (opens by itself when the current
  page is inside it). First sub-item: **Dashboards** (`/explorer/dashboards`).
- The performance page `Dashboard` is renamed **Server Monitor** (same route
  `/dashboard`, still first, admins only). *User decision.*
- Dashboards belong to a **workspace** (user decision): a tree
  Organization → Workspace → dashboards, like Data Model's split by
  organization. "New dashboard" asks a name in the chosen workspace.
- Editor: palette of chart types (recharts) dragged onto a 12-column grid
  (**react-grid-layout**, user decision); charts move and resize; each chart's
  ears: **Cube** (pick a cube or view of the workspace's model), **Measures**,
  **Dimensions**, **Time** (time dimension, granularity, date range),
  **Style** (title, chart type, legend). The chart reloads when its query
  changes. **Save** stores the whole dashboard.

## Non-goals

Sharing outside the workspace, filters across charts, scheduled refresh,
export, drill-down, dashboard versions history UI, mobile editing.

## Anti-goals

- Losing work silently: leaving with unsaved changes asks first; a save
  that lost the race to another user's save says so instead of overwriting.
- Charts querying a workspace other than their dashboard's.

## Constraints

- Storage: the existing workspace objects API (no server change):
  `GET/POST {base}/v1/workspaces/:id/objects?type=dashboard`,
  `GET/PUT/DELETE {base}/v1/objects/:id`; PUT carries `version` (optimistic
  concurrency, 409 on conflict). `type: "dashboard"`,
  `contentType: "application/json"`, `content` = the JSON below as a string.
  Read = workspace `view`; write = workspace `edit` (RBAC already enforces).
- Data: `{base}/v1/meta` and `{base}/v1/load` with `X-Cube-Workspace: <ws id>`
  of the dashboard and the session token.
- Needs RBAC (objects API exists only with it); without RBAC the page says so.
- Colors only from theme files (`no-hardcoded-colors` test); English UI.
- New dependency: `react-grid-layout` (React 18 compatible).

## Stored content (version 1)

```json
{
  "schema": 1,
  "charts": [
    {
      "id": "c1",
      "type": "bar | line | area | pie | kpi | table",
      "title": "Revenue by month",
      "layout": { "x": 0, "y": 0, "w": 6, "h": 8 },
      "query": {
        "cube": "Orders",
        "measures": ["Orders.count"],
        "dimensions": ["Orders.status"],
        "timeDimension": { "dimension": "Orders.createdAt", "granularity": "month", "dateRange": "Last 12 months" },
        "limit": 1000
      },
      "options": { "legend": true, "stacked": false }
    }
  ]
}
```

## Approaches

1. **react-grid-layout** — chosen: grid drag, resize, compaction, drop from
   outside built in; layout `{x,y,w,h}`.
2. @dnd-kit + hand-written resize/collisions: more code, more risk.
3. react-beautiful-dnd (already present): list reordering only, deprecated.

## Calls I made (correctable)

- Chart types: bar, line, area, pie, KPI (single number), table.
- Measures and dimensions are limited to the chosen cube's members.
- Date ranges: presets (Today, Last 7 days, Last 30 days, Last 12 months,
  This year, All time).
- Query limit 1000 rows; a pie shows the first 12 slices.
- Who edits: what RBAC says (workspace edit); viewers open read-only (no
  palette, no ears' edits, no Save).
- Delete dashboard and rename from the editor header; delete asks first.
- The dashboard list shows name, last update and who updated.

## Left to the builder

Visual details of the palette, ears and empty states; grid row height;
default sizes per chart type.
