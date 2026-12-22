# Dashboards on database connections

## Intent

A dashboard's visuals read from the cubes of its workspace. Users also need
visuals straight from a database connection: any connection of the
workspace's organization they may use, with the same RBAC (rows and columns)
the SQL Runner applies. Building a visual stays drag and drop by default; a
SQL statement is optional, for what a table alone cannot give (joins,
grouping, the database's own functions).

## Goals

- In the Data pane, next to the cubes: **Connections** → the connections the
  user may run on → their tables → the columns, dragged into wells like cube
  fields.
- **SQL source**: a named statement on a connection; its result columns are the
  fields.
- The visuals, formats, wells and the dashboard's filters (slicers) work on these
  fields as on cube fields: a filter on a table's column narrows the visuals of
  that source; `byName` reaches same-named columns of other sources and cubes.
- RBAC: every statement runs through `POST /v1/connections/:name/sql` with the
  **viewer's** rights (not the author's), in the dashboard's workspace. A viewer
  who may not read a table or column sees that visual's error, not the data.

## Non-goals

- Joins between two sources (or a source and a cube) in one visual: a visual
  reads one source, as it reads one set of joined cubes today.
- Writing to databases; changing the SQL Runner's rules.
- Pre-aggregations or caching of these statements.

## Anti-goals

- A statement that skips RBAC: nothing new on the server runs SQL; the existing
  endpoint, which rewrites every table read to what the user may see, does.
- Breaking existing dashboards: a chart with no source is a cube chart, as now.

## Constraints (found)

- `/v1/sql-connections` lists the connections; `/v1/connections/:name/sql-tables`
  the tables and the columns a user may read (a restricted user: modeled tables
  only, as in the SQL Runner); `/v1/connections/:name/sql` runs a SELECT with
  `{columns, rows}`, rows capped at `MAX_LIMIT`, the rewrite handles subqueries.
- The answers carry no column types (ClickHouse values come as strings).
- Charts hold `cube` and `wells` of member names (`cube.field`); `toCubeQuery`
  turns them into a `/load` query; filters (`filters.ts`) add `/load` filters by
  member; the pane lists `CubeMeta` (`meta.ts`).

## Approaches

1. **Sources as virtual cubes, the cube query compiled to SQL in the browser** —
   *picked*. Each source (a table, or a statement) appears as a `CubeMeta` named
   `src_<id>`; its columns are its dimensions, numeric ones also measures. The
   chart's `/load`-shaped query (with the dashboard's filters already applied) is
   compiled to one SELECT in the connection's dialect and sent to the SQL
   endpoint. Wells, visuals, filters, `byName` and options queries work unchanged.
2. A new server endpoint taking a `/load`-shaped query for a table. Same result,
   SQL generation in Rust; a server build per change and a second RBAC path to keep
   right. Not worth it while the SQL endpoint already enforces RBAC.
3. A visual-level SQL editor with no table picking. Simple, but not the default the
   user asked for, and dashboard filters would not reach it.

The user picked: table and columns by default, SQL optional.

## Decisions after the builder check (the implementer's calls)

- **The SQL Runner's rules stay as they are.** A restricted viewer's statements
  are rewritten and checked as in the SQL Runner: modeled tables only, functions
  from its allow-list only, no table functions. So a SQL source with `h5_slice`, or
  one on a table no cube reads, works for unrestricted users (platform admins)
  and shows the runner's refusal to anyone else. No Rust work.
- **The compiler emits only allow-listed functions** (`date_trunc`, `toStartOf*`,
  `date`, `year`, `month`, `quarter`, `lpad`, `concat`, `date_sub`, `dayofweek`,
  `trunc`, `count`, `sum`, `avg`, `min`, `max`, `count(DISTINCT …)`), so that
  generated statements pass for restricted viewers too.
- **Dialects:** the ones the runner parses (postgres family, redshift, mysql,
  clickhouse, bigquery, snowflake, databricks, hive, duckdb, sqlite, presto,
  trino). Any other connection (mssql, oracle, …) is listed but its source shows
  "Dashboards cannot read <dialect> connections yet".
- **Backslashes:** a filter value with one, on a dialect where the runner refuses
  them, makes that visual say so before anything is sent.
- **Time zone:** buckets in the database's own time zone; date presets resolved in
  the browser to calendar dates, as cube slicers already are. Documented, not
  converted.
- **Columns:** every selected expression gets an alias `c0, c1, …` and the answer
  is mapped back by alias (the endpoint orders columns by the first row's keys). A
  SQL source whose statement answers no rows cannot list its fields: it says so.

## Design

**Saved shape.** `DashboardSettings.sources: Source[]` (the settings already
travel with the charts through save, load and XML):
`{ id, connection, table?: string, sql?: string, name, columns: { name, kind:
'number'|'time'|'text' }[] }`. Exactly one of `table`/`sql`. A chart uses one via
`cube = 'src_<id>'`; fields are `src_<id>.<column>`; a measure is
`src_<id>.<column>__<agg>` with `agg` in sum, avg, min, max, count,
count_distinct, plus `src_<id>.__count` (rows).

**Adding a source.** Data pane → *Connections* section → pick a connection
(from `/v1/sql-connections`, for the dashboard's workspace) → a table (from
`sql-tables`, columns the user may read) or *New SQL…* (a small editor, with a
*Run* preview). Column kinds are guessed from up to 200 sample rows (numbers;
ISO dates/timestamps; else text) and can be changed in the field's menu.

**Fields in the pane.** A source lists its columns; a number column dropped in a
value well becomes `sum` (menu: avg, min, max, count, distinct count). Time
columns take the chart's granularity, as cube time dimensions.

**Compilation** (`sourceSql.ts`, pure, tested per dialect):
`SELECT <dims>, <time buckets>, <aggs> FROM <table | (<sql>) AS q> WHERE
<filters> GROUP BY <dims, buckets> ORDER BY … LIMIT n`.
Filters: equals / notEquals / in / contains / gt(e) / lt(e) / set / notSet /
inDateRange / dateRange presets resolved to dates. Dialects: postgres, mysql,
mssql, clickhouse, duckdb, snowflake, bigquery, trino/presto, oracle, generic
(the bucket and quoting differ). Identifiers quoted; values as escaped literals.

**Loading.** `loadQuery` dispatches by the query's members: `src_*` → compile →
`POST /v1/connections/:name/sql` with `X-Cube-Workspace` = dashboard's workspace;
rows reshaped to the `/load` row shape (`src_<id>.<col>` keys, time keys with
granularity). Errors show in the visual as today.

**Viewing.** A viewer without the connection or a column gets the server's
message in that visual only; the rest of the dashboard loads.

**Import/export.** `sources` go in the dashboard's XML.

## Left to the builder

Pane layout details, naming of the aggregation menu, the sample size, how a
source is renamed or removed (removing one used by charts asks first).
