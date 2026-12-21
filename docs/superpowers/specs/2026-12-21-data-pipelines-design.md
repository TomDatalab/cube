# Data Ingestion / Pipeline — design

Date: 2026-12-21. Status: the user delegated the implementation choices ("pode seguir com
suas escolhas") and asked for: drag-and-drop components (SSIS / DataStage /
PowerCenter style), aggregation, conversion between many formats (e.g. DAT in,
H5 out), a very friendly UI, RBAC, XML export/import, a published endpoint per
pipeline to run it and read the status of a run, a monitoring area, streaming
components, everything reachable both from the UI and the API (listed in APIs),
and "the best, most performant ingestion tool possible". Visual reference:
`TomDatalab/sofiadb` `FrontEnd/src/pages/pipeline` (React Flow canvas, small
icon nodes with the name under them, toolbar Save / Settings / Executions /
Schedule / Validate / Export / Import, pipeline list with the last runs).

## Goals

- A new item **Data Ingestion / Pipeline** under Data Engineering (after Data
  Model): list of pipelines, visual editor, monitor of runs, run detail.
- Batch pipelines: sources → transformations → destinations, any DAG.
- Streaming pipelines: continuous sources processed in micro-batches (windows).
- Every action in the UI is an API call documented in the API catalog.
- Performance first.

Non-goals (now): distributed execution on several machines; Spark; CDC from
database logs; a visual expression builder beyond a rule list (SQL
expressions are accepted).

Anti-goals: a pipeline that silently skips RBAC (rules of the user apply to
every source read from a connection, `sql_write` is needed to write into a
connection, file permissions to read/write the Storage); a UI that needs SQL
to do common work.

## Approaches considered

1. **Embedded DuckDB per run (chosen).** Vectorized, columnar, multi-threaded,
   spills to disk past its memory limit; reads/writes CSV/DAT/Parquet/JSON/XLSX
   (extensions already on the server: parquet, json, excel, httpfs). The
   transformations of a pipeline compile to one SQL plan per destination
   (views), so DuckDB optimizes the whole chain (filter push-down, projection
   pruning, parallel scans) instead of moving rows node by node.
2. Row-by-row engine in Rust over `serde_json::Value`: simple, but one to two
   orders of magnitude slower and no spilling.
3. DataFusion: fast too, but fewer formats (no XLSX/fixed width) and more code
   for the same features; already used for federation, kept for that.

## Identity

Pipelines and runs use **UUIDv7** ids: globally unique like v4, but
time-ordered, so they sort by creation and index well (better than a v4
for the runs table that only grows). The published endpoint of a pipeline is
`POST /cube/v1/pipelines/{id}/runs`.

## Definition (JSON, `version: 1`)

```json
{
  "version": 1,
  "mode": "batch",            // or "streaming"
  "nodes": [{ "id": "n1", "type": "source.storage", "name": "Readings",
              "position": { "x": 80, "y": 120 }, "config": { } }],
  "edges": [{ "id": "e1", "from": "n1", "fromPort": "out", "to": "n2", "toPort": "in" }],
  "settings": { "threads": 0, "memoryLimitMb": 0, "timeoutSeconds": 3600,
                "maxSourceRows": 5000000, "metrics": "fast" },
  "streaming": { "windowSeconds": 10, "maxRuntimeMinutes": 0, "maxBufferedEvents": 1000000 },
  "parameters": [{ "name": "day", "default": "2026-01-01" }]
}
```

`${name}` inside any string of a node's config is replaced with the run's
parameter (from the run request, else its default). `threads`/`memoryLimitMb`
0 = DuckDB's default. `metrics`: `fast` (rows counted at sources and
destinations) or `detailed` (every node materialized and counted).

Ports: one input `in` and one output `out`, except: `transform.join`
inputs `left`, `right`; `transform.union` input `in` (many edges);
`transform.split` outputs = each branch `name` plus `default`.
Sources have no input; destinations no output.

## Components (type → config)

Sources
- `source.connection` `{ connection, mode: "table"|"sql", table, sql }` — read through the
  SQL runner rewrite: the rules (row filters, blocked columns) of who runs apply.
- `source.storage` `{ path, format, options }` — a file of the workspace Storage
  (`path` = `folder path/name`, globs `*.csv` allowed). `format`: `auto|csv|tsv|dat|txt|fixed|parquet|json|ndjson|xlsx|h5|xml`.
  `options`: `delimiter`, `header` (bool), `skipRows`, `quote`, `encoding`,
  `fixedWidths` `[{name,start,width}]` (fixed), `sheet` (xlsx), `dataset` (h5),
  `recordPath` (json/xml, e.g. `items.item`), `dateFormat`.
- `source.http` `{ url, method, headers: [{name,value}], body, recordPath, format: json|csv|ndjson, pagination: { kind: none|page|offset, param, size, maxPages } }`
- `source.inline` `{ format: "csv", text }` — data typed in the editor.
- `source.generator` `{ rows, columns: [{ name, kind: sequence|random_int|random_float|uuid|timestamp|choice|text, min, max, values, start, step }] }`

Transformations
- `transform.filter` `{ mode: "rules"|"sql", match: "all"|"any", rules: [{ column, op, value }], condition }`
  ops: `=,!=,>,>=,<,<=,contains,starts_with,ends_with,in,not_in,is_null,not_null,between,regex`.
- `transform.select` `{ columns: [{ name, as, keep }] }` (order = output order).
- `transform.derive` `{ columns: [{ name, expression }] }` (SQL expressions).
- `transform.convert` `{ columns: [{ name, type, format }], onError: "null"|"fail" }`
  types: `string,integer,bigint,double,decimal(p,s),boolean,date,timestamp,time,json`.
- `transform.aggregate` `{ groupBy: [col], timeBucket: { column, interval } | null,
  measures: [{ column, fn, as, param }] }` fns: `count,count_distinct,sum,avg,min,max,median,
  stddev,variance,first,last,mode,percentile,string_agg`.
- `transform.sort` `{ keys: [{ column, desc, nullsFirst }] }`
- `transform.distinct` `{ columns: [] }` (empty = whole row).
- `transform.join` `{ kind: inner|left|right|full|semi|anti, on: [{ left, right }] }`
- `transform.union` `{ byName: true, distinct: false }`
- `transform.split` `{ branches: [{ name, condition }] }` (+ `default`).
- `transform.pivot` `{ index: [col], column, value, fn }`
- `transform.unpivot` `{ columns: [col], nameAs, valueAs }`
- `transform.window` `{ partitionBy: [col], orderBy: [{column, desc}], functions:
  [{ fn: row_number|rank|dense_rank|lag|lead|running_sum|running_avg|moving_avg|percent_rank, column, as, size }] }`
- `transform.fill` `{ columns: [{ name, strategy: value|previous|next|mean|zero, value }] }`
- `transform.split_column` `{ column, delimiter, into: [names], keep }`
- `transform.flatten` `{ column }` (unnest a JSON array/struct column into rows/columns).
- `transform.limit` `{ rows, samplePercent }`
- `transform.quality` `{ rules: [{ column, check: not_null|unique|range|regex|in_set, min, max,
  pattern, values }], action: fail|drop|flag }` (flag adds `_quality_errors`).
- `transform.sql` `{ sql }` — the input is the table `input` (join: `left`, `right`).

Destinations
- `sink.storage` `{ folder, fileName, format, compression, options, mode: "overwrite"|"new" }`
  formats: `parquet,csv,tsv,dat,fixed,json,ndjson,xlsx,h5,xml`; `fileName` accepts
  `{pipeline} {run} {date} {time} {window}`; compression (parquet): `zstd|snappy|gzip|none`.
- `sink.connection` `{ connection, table, mode: append|replace|truncate|create|upsert, keys, batchSize }`
  — needs `sql_write`.

Streaming (mode `streaming` only; a stream source feeds the DAG every window)
- `stream.kafka` `{ brokers, topic, groupId, startFrom: latest|earliest, format: json|csv|text, tls }`
- `stream.websocket` `{ url, subscribe (text sent after connect), recordPath, format: json|text }`
- `stream.http_poll` `{ url, intervalSeconds, headers, recordPath }`
- `stream.generator` `{ eventsPerSecond, columns: [...] }` (as `source.generator`; IoT simulator)
- `stream.window` `{ timeColumn, size, measures: [...], groupBy: [...] }` — a tumbling
  window aggregation (window start/end columns added).
- `sink.kafka` `{ brokers, topic, format: json, tls }`
Batch sources in a streaming pipeline are read once at start (enrichment joins).
Destinations append per window (`sink.storage` writes one file per window).

## Engine

- One run = a tokio task; DuckDB work in `spawn_blocking`; an in-memory DuckDB
  with `threads`, `memory_limit`, `temp_directory` (spills) set from settings.
- Sources materialize into `n_<id>` tables (files read by DuckDB directly;
  connection/HTTP rows through a temporary NDJSON file read by `read_json`).
- Transformations become views (`fast`) or tables (`detailed`, or a node read by
  more than one destination/branch is materialized once).
- Destinations: `COPY (SELECT …) TO file` (csv/parquet/json/xlsx), written into a
  run work dir and uploaded to the Storage; H5 and XML written by Rust from Arrow
  batches; connection writes in multi-row INSERT batches (dialect quoting) run
  in parallel.
- Cancellation interrupts DuckDB; a global semaphore (`CUBE_PIPELINES_MAX_CONCURRENT`,
  4) queues runs; on start, runs left `queued/running` by a stop become `failed`.
- Metrics per node: status, rows, duration, error. Logs bounded (2,000 lines).

## Storage (cube_app Postgres)

- `pipelines (id uuid, workspace_id uuid, name, description, mode, definition jsonb,
  version int, schedule jsonb, schedule_user, created_by, updated_by, created_at, updated_at)`.
- `pipeline_runs (id uuid, pipeline_id, workspace_id, pipeline_version, definition jsonb,
  status queued|running|succeeded|failed|cancelled, trigger manual|api|schedule, run_by,
  params jsonb, queued_at, started_at, finished_at, rows_read, rows_written, bytes_written,
  nodes jsonb, logs jsonb, outputs jsonb, error)`.

## API (`/cube/v1`, header `x-cube-workspace`, API scope `data`)

| Method | Path | Permission |
|---|---|---|
| GET | `/pipelines` | view |
| POST | `/pipelines` | write_objects |
| GET | `/pipelines/components` | view |
| POST | `/pipelines/validate` | view |
| POST | `/pipelines/preview` `{definition, node, limit}` | execute (+ node RBAC) |
| POST | `/pipelines/import` (XML or JSON body) | write_objects |
| GET/PUT/DELETE | `/pipelines/{id}` | view / write_objects |
| POST | `/pipelines/{id}/duplicate` | write_objects |
| GET | `/pipelines/{id}/export?format=xml\|json` | view |
| PUT/DELETE | `/pipelines/{id}/schedule` | write_objects + execute |
| POST | `/pipelines/{id}/runs` `{params, wait}` → 202 `{runId, status, statusUrl}` | execute |
| GET | `/pipelines/{id}/runs` | view |
| GET | `/pipeline-runs?status&pipeline&trigger&limit&before` | view |
| GET | `/pipeline-runs/stats?days` | view |
| GET | `/pipeline-runs/{runId}` | view |
| POST | `/pipeline-runs/{runId}/cancel` | execute |

PUT `/pipelines/{id}` takes `expectedVersion` (409 on conflict). Schedule:
`{ kind: interval|daily|weekly, everyMinutes, at: "HH:MM", days: [0-6], timezone, enabled }`;
scheduled runs run as the user who set the schedule, checked at each run.
RBAC permission `execute` is relabelled "Execute (run pipelines)".

## XML

```xml
<?xml version="1.0" encoding="UTF-8"?>
<pipeline xmlns="urn:cube:pipeline:1" id="…" name="…" mode="batch" version="3">
  <description>…</description>
  <settings><property name="threads" type="number">4</property></settings>
  <parameters><parameter name="day" default="2026-01-01"/></parameters>
  <components>
    <component id="n1" type="source.storage" name="Readings" x="80" y="120">
      <property name="path">raw/readings.dat</property>
      <property name="options"><property name="delimiter">|</property></property>
      <property name="columns" type="list"><item>…</item></property>
    </component>
  </components>
  <links><link id="e1" from="n1" fromPort="out" to="n2" toPort="in"/></links>
  <schedule kind="daily" at="02:00" enabled="true"/>
</pipeline>
```

Config JSON ↔ `<property>`: objects nest `<property>`, arrays are `type="list"`
with `<item>`, scalars carry `type` (`string` default, `number`, `boolean`, `null`).

## UI

- `/pipelines`: list (name, mode badge, last 10 run dots, schedule, updated,
  actions run / edit / duplicate / export XML / delete), New (blank or a
  template: CSV→Parquet, DAT→H5, Database→Data lake, Aggregate daily, Kafka→Parquet
  windows, WebSocket→table), Import XML.
- `/pipelines/:id`: toolbar (name, Save Ctrl+S, Validate, Run, Schedule,
  Executions, Export XML, Import XML, API, Settings), left palette (search,
  categories Sources / Transform / Destinations / Streaming, drag or click),
  React Flow canvas (snap grid, minimap, auto-layout, undo/redo, delete,
  duplicate; nodes: icon tile in the category colour, name below, summary, run
  status and rows), right panel with a friendly form per component (column
  pickers from the upstream preview), bottom data preview of the selected node.
- `/pipelines/monitor`: KPIs (runs, success rate, rows, average duration),
  runs per day by status, runs table with filters, live refresh.
- `/pipelines/runs/:runId`: read-only DAG coloured by node status, node
  metrics, logs, outputs, error, Cancel / Run again; live counters for streams.
