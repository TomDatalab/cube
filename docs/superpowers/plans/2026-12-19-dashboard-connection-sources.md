# Dashboards on database connections — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A dashboard visual reads a table or a SQL statement of any connection the viewer may use, with the SQL Runner's RBAC, built by drag and drop like a cube visual.

**Architecture:** Each source is shown to the dashboard as a virtual cube (`CubeMeta` named `src_<id>`), so wells, visuals and filters work unchanged. The chart's `/load`-shaped query, with the dashboard filters already applied, is compiled in the browser to one SELECT in the connection's dialect and run by `POST /v1/connections/:name/sql` with the dashboard's workspace, which applies the viewer's RBAC. No server change.

**Tech Stack:** React 18, TypeScript, vitest + @testing-library, the playground's `tw:` Tailwind classes and `SimpleSelect`/`Dialog` components.

**Spec:** `docs/superpowers/specs/2026-12-19-dashboard-connection-sources-design.md`

## Global Constraints

- Package: `packages/cubejs-playground`; tests `npx vitest run --testTimeout=60000 <file>`; typecheck `npx tsc --noEmit -p .`.
- Member names: field `src_<id>.<column>`; measure `src_<id>.<column>__<agg>`, `agg` ∈ `sum | avg | min | max | count | count_distinct`; row count `src_<id>.__count`.
- Generated SQL uses only the runner's allow-listed functions (spec, "Decisions").
- Supported dialects (the strings `sql-tables` returns): `postgres, redshift, mysql, clickhouse, bigquery, snowflake, databricks, hive, duckdb, sqlite, presto, trino` (plus `crate, questdb, vertica` → postgres). Other: error `Dashboards cannot read <dialect> connections yet`.
- Dialects refusing backslashes: `mysql, clickhouse, bigquery, snowflake, databricks, hive` → a filter value with `\` gives `This connection does not accept backslashes in values`.
- Row cap: the chart's existing `QUERY_LIMIT` / `MAP_QUERY_LIMIT`, never above 10000.
- A chart without `src_` members keeps calling `/v1/load` exactly as today.
- Commits only when the user asks: the Commit steps are skipped until then.

## Review Focus

1. A column name with spaces, upper case or a quote (`"Bacia Nome"`) → quoted for the dialect, the visual loads. (Task 2 test `quotes_odd_identifiers`.)
2. A filter value with a single quote (`D'Ávila`) → escaped by doubling, not refused. (Task 2 test `escapes_quotes_in_values`.)
3. A viewer who may not read the connection or a column → that visual shows the server's message; the other visuals load. (Task 3 test `a_refused_source_fails_only_its_visual`.)
4. A source whose connection was removed or renamed → the dashboard opens; its visuals say `No connection named …`. (Task 3 same test, 404 case.)
5. An old dashboard with no `sources` in its settings → opens unchanged, saves without a `sources` key change in charts. (Task 1 test `old_dashboards_have_no_sources`.)

---

### Task 1: Sources model (`sources.ts`) and persistence

**Files:**
- Create: `src/pages/Explorer/sources.ts`
- Modify: `src/pages/Explorer/dashboards.ts` (`DashboardSettings`, `defaultSettings`, `parseContent`, `serialize`), `src/pages/Explorer/xml.ts` (`dashboardXml`, `parseDashboardXml`)
- Test: `src/__tests__/explorer-sources.test.ts`

**Interfaces — Produces:**
- `type ColumnKind = 'number' | 'time' | 'text'`
- `type Source = { id: string; name: string; connection: string; table?: string; sql?: string; columns: { name: string; kind: ColumnKind }[] }`
- `type Agg = 'sum'|'avg'|'min'|'max'|'count'|'count_distinct'`; `AGGS: Agg[]`
- `DashboardSettings = { sync: boolean; sources: Source[] }` (`defaultSettings()` → `sources: []`)
- `const SOURCE_PREFIX = 'src_'`; `sourceCubeName(id) => 'src_'+id`; `isSourceMember(member: string): boolean`
- `parseMember(member): { sourceId: string; column: string | null; agg: Agg | null; count: boolean } | null`
- `sourceCube(source: Source): CubeMeta` — `kind: 'source'` (extend `CubeMeta.kind` union), title = `name`; dimensions: text and number columns; timeDimensions: time columns; measures: `__count` ("Count of rows") and `<col>__sum` for each number column (title `Sum of <col>`), each Member's `type` = column kind.
- `measureTitle(col, agg)`: `Sum of x`, `Average of x`, `Min of x`, `Max of x`, `Count of x`, `Distinct count of x`.
- `guessKinds(columns: string[], rows: unknown[][]): ColumnKind[]` — over non-null values: all numeric (number, or string matching `/^-?\d+(\.\d+)?([eE][-+]?\d+)?$/`) → number; all `/^\d{4}-\d{2}-\d{2}([ T]\d{2}:\d{2}(:\d{2}(\.\d+)?)?)?(Z|[+-]\d{2}:?\d{2})?$/` → time; else text; all null → text.
- `newSourceId(existing: Source[]): string` (`s` + base36, unique).

- [ ] **Step 1: Write the failing tests** — `guessKinds` (numbers as strings → number; `2024-07-16T23:16:30.000` → time; mixed → text; nulls skipped); `sourceCube` member names and titles; `parseMember('src_a1.valor__avg')` → `{sourceId:'a1', column:'valor', agg:'avg', count:false}`, `parseMember('src_a1.__count')` → count true, `parseMember('Orders.count')` → null; `old_dashboards_have_no_sources` (parseContent of `{"charts":[]}` → `settings.sources` = []); round trip of `serialize` + `parseContent` and of `dashboardXml` + `parseDashboardXml` keeping a table source and a SQL source (SQL with `<`, `&`, newlines).
- [ ] **Step 2: Run, verify FAIL** — `npx vitest run --testTimeout=60000 src/__tests__/explorer-sources.test.ts`.
- [ ] **Step 3: Implement** as specified; XML: `<sources><source id name connection table?>` with the SQL as the element's text (escaped by `escapeXml`). Drop sources that fail to parse with a warning, as charts do.
- [ ] **Step 4: Run, verify PASS**; run `explorer-dashboards.test.ts` and `explorer-editor.test.ts` (no regressions).
- [ ] **Step 5: Commit** `feat(dashboards): sources of a dashboard as virtual cubes`.

### Task 2: Compiler (`sourceSql.ts`)

**Files:**
- Create: `src/pages/Explorer/sourceSql.ts`
- Test: `src/__tests__/explorer-source-sql.test.ts`

**Interfaces:**
- Consumes: `Source`, `parseMember`, `Agg` (Task 1); `periodRange` (filters.ts) for `dateRange` presets.
- Produces: `compileSourceQuery(source: Source, dialect: string, query: Record<string, any>): { sql: string; columns: { alias: string; key: string }[] }` — throws `Error` with the user-facing message. `key` is the `/load` row key (`src_x.col`, `src_x.col.month` for a bucketed time, the measure name).
- `quoteIdent(name, dialect)`: bare when `/^[a-z_][a-z0-9_]*$/`, else `"…"` (`` `…` `` for mysql, bigquery, databricks, hive; doubling the quote char inside).
- `literal(value, dialect)`: numbers bare; strings `'…'` with `'` doubled; refuses `\` on the backslash dialects.

Rules:
- FROM: `table` as written (it comes from `sql-tables`), or `(<sql without trailing ;>) AS q`.
- SELECT each dimension, each time dimension bucket, each measure, aliased `c0, c1, …` in that order; GROUP BY the non-measure aliases' expressions when any measure exists; ORDER BY per `query.order` (by expression); LIMIT `query.limit` (≤ 10000).
- Measures: `sum(x)`, `avg(x)`, `min(x)`, `max(x)`, `count(x)`, `count(DISTINCT x)`, `count(*)`.
- Buckets (`granularity` day/week/month/quarter/year):
  - `date_trunc('<g>', x)`: postgres family, redshift, snowflake, duckdb, presto, trino, databricks.
  - clickhouse: `toStartOfDay|toStartOfWeek(x, 1)|toStartOfMonth|toStartOfQuarter|toStartOfYear(x)`.
  - bigquery: `date_trunc(x, DAY|WEEK(MONDAY)|MONTH|QUARTER|YEAR)`.
  - mysql: day `date(x)`; week `date_sub(date(x), INTERVAL (dayofweek(x) + 5) % 7 DAY)`; month `concat(year(x), '-', lpad(month(x), 2, '0'), '-01')`; quarter `concat(year(x), '-', lpad((quarter(x) - 1) * 3 + 1, 2, '0'), '-01')`; year `concat(year(x), '-01-01')`.
  - hive: day `to_date(x)`; month `trunc(x, 'MM')`; year `trunc(x, 'YY')`; quarter `trunc(x, 'Q')`; week `date_sub(to_date(x), (dayofweek(x) + 5) % 7)`.
  - sqlite: `date(x)`, `date(x, 'weekday 0', '-6 days')`, `date(x, 'start of month')`, `date(x, 'start of year')`; quarter: error `Quarters are not available on SQLite`.
- Filters (`query.filters`, including `and`/`or` groups; `timeDimensions[].dateRange` string presets via `periodRange`, arrays `[from, to]`): `equals`/`notEquals` (`IN`/`NOT IN`), `contains`/`notContains` (`lower(x) LIKE lower('%v%')`), `startsWith`/`endsWith`, `gt gte lt lte`, `set`/`notSet`, `inDateRange` (`x >= 'from' AND x < 'to' + 1 day`, the end day included), `beforeDate`/`afterDate`. A filter on a measure goes in HAVING. A member of another source or a cube: error `A filter reached a field this source does not have` (should not happen: filters.ts routes by cube).
- Unsupported dialect: Global Constraints message.

- [ ] **Step 1: Write the failing tests** — one SQL snapshot (exact string) per dialect family for: a bar chart query (1 dimension + `__sum` measure, order desc, limit); a time series by month with `dateRange: 'Last 30 days'` (fixed `today`); `quotes_odd_identifiers`; `escapes_quotes_in_values`; backslash refused on clickhouse, accepted on postgres; SQL source wrapped `(…) AS q` with a trailing `;` dropped; `count_distinct`; a measure filter → HAVING; `mssql` → the unsupported message; sqlite quarter → its message; `columns` aliases match keys incl. `src_a.dt.month`.
- [ ] **Step 2: Run, verify FAIL.**
- [ ] **Step 3: Implement** `compileSourceQuery` (pure; inject `today` via an optional 4th param `today = new Date()` for `periodRange`).
- [ ] **Step 4: Run, verify PASS**; `npx tsc --noEmit -p .`.
- [ ] **Step 5: Commit** `feat(dashboards): compile a visual's query to the SQL of a connection`.

### Task 3: Loading through the SQL endpoint, one loader for every visual

**Files:**
- Create: `src/pages/Explorer/sourceLoad.ts`
- Modify: `src/pages/Explorer/sqlRunner.ts` (`runSql`, `fetchSqlTables`, `fetchSqlConnections` take an optional `workspaceId`, sent as the workspace header instead of the session's), `src/pages/Explorer/load.ts`, `src/pages/Explorer/ChartView.tsx` (lines ~81, ~116, ~1143), `src/pages/Explorer/slicers.tsx` (~45), `src/pages/Explorer/filterContext.tsx` (~75)
- Test: `src/__tests__/explorer-source-load.test.ts`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `loadSourceRows(basePath: string, workspaceId: string, source: Source, query: Record<string, any>): Promise<Row[]>` — dialect from `fetchSqlTables(…).dialect`, cached per `workspaceId+connection` for the page's life; runs the compiled SQL with `limit` = the query's; maps each answer row by alias → `/load` keys; errors carry the server's message.
  - `type Loader = (query: Record<string, any>) => Promise<Row[]>`
  - `SourcesProvider({ basePath, workspaceId, sources, children })` and `useLoader(): Loader` — a query whose members (measures, dimensions, timeDimensions[].dimension, filters' members) are all of one `src_` source → `loadSourceRows`; none → `loadQuery` (unchanged `/v1/load`); mixed or two sources → reject `A visual reads one source: remove the fields of <name>`. Default context value (no provider) = `loadQuery` for the given basePath/workspace, so untouched pages keep working.
  - The four call sites use `useLoader()` instead of `loadQuery`/`loadRows`.

- [ ] **Step 1: Write the failing tests** (mock `fetch`): a source query posts to `/v1/connections/bossa_sfdb/sql` with header `X-Cube-Workspace: <dashboard workspace>` and returns rows keyed `src_a.bacia`, `src_a.valor__sum`; a cube query still posts to `/v1/load`; `a_refused_source_fails_only_its_visual` (403 and 404 answers reject with the server's `error`, a second cube query in the same provider resolves); dialect fetched once for two queries; mixed members rejected with the message.
- [ ] **Step 2: Run, verify FAIL.**
- [ ] **Step 3: Implement**; wrap the dashboard tree: `<SourcesProvider>` outside `<FilterProvider>` in `DashboardEditor.tsx` (~439), fed `dashboard.settings.sources`.
- [ ] **Step 4: Run, verify PASS**; run the whole explorer suite `npx vitest run --testTimeout=60000 src/__tests__/explorer-*` (no regressions).
- [ ] **Step 5: Commit** `feat(dashboards): load a source's visuals through the SQL runner`.

### Task 4: Data pane — connections, tables, SQL, aggregations

**Files:**
- Create: `src/pages/Explorer/SourceDialog.tsx`
- Modify: `src/pages/Explorer/Panes.tsx` (`DataPane`), `src/pages/Explorer/DashboardEditor.tsx` (merge `sources.map(sourceCube)` into `cubes` given to the pane, `lookup`, filters and charts; add/rename/remove sources in `settings`, saved like other settings changes)
- Test: `src/__tests__/explorer-source-pane.test.tsx`

**Interfaces:**
- Consumes: Tasks 1–3 (`fetchSqlConnections(basePath, workspaceId)`, `fetchSqlTables`, `runSql`, `guessKinds`, `newSourceId`, `sourceCube`, `measureTitle`).
- Produces: `SourceDialog({ basePath, workspaceId, initial?: Source, onSave(source: Source), onClose })`.

Behavior:
- The cube select groups: `Cubes`, `Views`, `Connections` (the sources). Below it, when not read-only: button `Add connection source` (`data-testid="add-source"`) opens `SourceDialog`.
- `SourceDialog`: connection select (`fetchSqlConnections`, each with its DB icon from `env-vars-db-map` logos as in the SQL Runner selector); mode tabs `Table` | `SQL`; Table: list from `fetchSqlTables` (unavailable tables disabled with their reason); SQL: textarea + `Run preview` (`runSql` limit 200, shows up to 20 rows). Name defaults to the table, or `SQL <n>`. On save, kinds come from `guessKinds` over a 200-row sample (`SELECT * FROM <table>` compiled with `quoteIdent` for the table route, the statement for SQL); an empty answer for SQL → `The statement returned no rows: its fields come from its rows`.
- With a source selected, the field list shows `Columns` (each with a kind select number/time/text, editable when not read-only; a change updates the source) and `Measures`: `Count of rows`, and per number column a row with an aggregation select (default `sum`) whose checkbox/drag adds `src_x.col__<agg>`.
- Source menu (⋯ next to the select): Edit (opens the dialog), Remove — when charts use it, confirm `N visuals use <name>; they will be emptied.` and clear those charts' `cube`/`wells`.

- [ ] **Step 1: Write the failing tests** (mock fetch): opening the dialog lists connections; picking `bossa_sfdb` → table `wells` → Save adds a source and the select shows it under Connections; ticking `valor` with `avg` adds `src_<id>.valor__avg` to the chart; changing a column's kind to time moves it under Time; SQL mode with an empty preview shows the message; Remove with a chart using it asks and empties the chart; read-only hides `add-source` and kind selects.
- [ ] **Step 2: Run, verify FAIL.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run, verify PASS**; full suite `npx vitest run --testTimeout=60000`; `npx tsc --noEmit -p .`.
- [ ] **Step 5: Commit** `feat(dashboards): pick connection tables and SQL in the Data pane`.

### Task 5: Build, deploy, live check

- [ ] **Step 1:** `./node_modules/.bin/vite build`; back up `/data/root/cube-rust/playground` to `playground.bak-20261219-sources`; `./install-playground.sh <repo>/packages/cubejs-playground/build`.
- [ ] **Step 2:** In the browser as admin, on a test dashboard created for the check in bossa's Workspace: add `bossa_sfdb` → a table; bar chart by a text column with `Sum of` a number column; a line by month; a dropdown filter on the text column narrows the bar chart; a SQL source with a `GROUP BY`; confirm with the SQL Runner that the numbers match. Then delete the test dashboard.
- [ ] **Step 3:** Report; no commit until the user asks.
