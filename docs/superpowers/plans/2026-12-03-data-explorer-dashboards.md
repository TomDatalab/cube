# Data Explorer Dashboards Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Users build, save and reopen drag'n'drop recharts dashboards per workspace under a new DATA EXPLORER sidebar section.

**Architecture:** Playground only. Dashboards are workspace objects (`type: dashboard`, JSON content, optimistic `version`); charts query `/v1/meta` and `/v1/load` scoped by `X-Cube-Workspace`. react-grid-layout places charts; each chart has edge tabs to edit its query.

**Tech Stack:** React 18, react-grid-layout 1.5.1, recharts 2.12.7, vitest + jsdom.

**Spec:** `docs/superpowers/specs/2026-12-03-data-explorer-dashboards-design.md`

## Global Constraints

- English UI; colors only via theme files (`no-hardcoded-colors` test).
- Object `type: "dashboard"`, `contentType: "application/json"`, content `{ "schema": 1, "charts": [...] }` as in the spec.
- Chart types `bar | line | area | pie | kpi | table`; limit 1000; pie 12 slices.
- Date presets: Today, Last 7 days, Last 30 days, Last 12 months, This year, All time.
- Grid: 12 columns. Sidebar: DATA EXPLORER divider like ADMINISTRATION, closed by default; Server Monitor rename.
- No Claude attribution in commits.

## Review Focus

- Saving after another user saved (409): message, no overwrite (Task 2 test `save conflict`).
- Malformed or older stored content: opens as an empty dashboard with a warning, never crashes (Task 1 test `parses bad content`).
- A chart whose cube or members vanished from the model: the chart shows an error, others still load (Task 3 test `unknown member`).
- Viewer without write permission: read-only editor (Task 4 test `read only`).
- Leaving with unsaved changes asks first (Task 4 test `dirty guard`).

---

### Task 1: Model and API (`pages/Explorer/dashboards.ts`)
- Types `Dashboard`, `ChartSpec`, `ChartQuery`; `parseContent(text): { charts, warning? }`, `serialize(d)`.
- `toCubeQuery(q: ChartQuery): object | null` (null without a measure or a dimension; dateRange "All time" → no dateRange).
- API: `listWorkspaces()`, `listDashboards(wsId)`, `getDashboard(id)`, `createDashboard(wsId, name)`, `saveDashboard(d)` → `{ ok } | { conflict } | { error }`, `deleteDashboard(id)`.
- Tests: parse/serialize round trip, bad content, toCubeQuery cases, save 409 → conflict.

### Task 2: Sidebar and routes
- `NavPage.section` gains `'explorer'`; generic divider sections ADMINISTRATION and DATA EXPLORER; rename Dashboard → Server Monitor.
- Routes `/explorer/dashboards` (list) and `/explorer/dashboards/:id` (editor).
- Tests: sidebar order and closed sections, Server Monitor label.

### Task 3: Chart rendering (`pages/Explorer/ChartView.tsx`)
- Loads `toCubeQuery` through `/v1/load` with the workspace header; renders bar/line/area/pie/kpi/table from the result; errors per chart.
- Tests: kpi value, table rows, unknown member error.

### Task 4: List and editor pages
- List: tree Organization → Workspace → dashboards; New dashboard dialog.
- Editor: name, Save, Delete, palette (drag into grid via react-grid-layout `isDroppable`), chart cards with ears (Cube, Measures, Dimensions, Time, Style).
- Tests: create flow, drop adds a chart, save sends content+version, read only, dirty guard.
- Build, install locally, commit.
