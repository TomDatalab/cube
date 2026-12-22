# Model com várias conexões (federação com DataFusion) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A model's tables can come from any connection of its organization and be joined across connections. A cube whose tables, or whose `cube_joins` neighbours, span connections is built on the organization's federated connection. That connection runs the planner's SQL in Apache DataFusion inside `cube-server` and reads each table through the existing `cubedriver` driver of its connection.

**Architecture:**
- **`cubedriver::federation` (new, feature `federation`).**
  - `convert.rs`: driver rows ↔ Arrow `RecordBatch`.
  - `source.rs`: a `TableProvider` over one `Arc<dyn Driver>` table. Projection, translatable filters and the limit go to the source as SQL in its own quoting.
  - `mod.rs`: `FederatedDriver`, a `Driver` that runs a query in a DataFusion `SessionContext` with one catalog per source connection. It registers only the tables the SQL names and enforces a memory pool.
- **`cubeserver`.**
  - `rbac/federation.rs` (new): the per-organization federated data source names and their source lists, declared at start-up next to RBAC's data sources. `driver_factory` builds a `FederatedDriver` whose child drivers come from the same factory.
  - The model definition gets `ModelTable.dataSource`. Validation, types, DDL and the columns check use the table's connection.
  - `build_all` decides each cube's target: the single connection, or the federated one for a multi-connection `cube_joins` component. Federated cubes get three-part Postgres-quoted table names and `meta.federatedSources`.
  - `enforce.rs` checks a federated cube against every source connection.
- **Playground.** `ModelTable.dataSource`, per-table columns and dialect, a connection picker in table properties, a connection badge on table cards, a "Multiple connections" badge on federated cubes, and Create in database grouped by connection.

**Tech Stack:**
- Rust workspace `rust/cube`: tokio, axum, `serde_yaml`.
- `datafusion` (new): the release whose `arrow` dependency is 58.x, because the workspace already uses `arrow = "58"`.
  - Default features off, except `sql` and `unicode_expressions`, plus the date/time and regex functions it needs: `datetime_expressions` and `regex_expressions` in the releases that still have those feature names.
- Playground: React 18, vitest. No new npm dependency.

**Spec:** `docs/superpowers/specs/2026-11-28-model-federacao-design.md`. All of it applies, including "Decisões tomadas na revisão".

## Global Constraints

- **Feature.**
  - Cargo feature `federation = ["dep:datafusion"]` in `cubedriver`, added to its `default` list.
  - `cubedriver` must keep building with `--no-default-features`.
  - The `datafusion` 7.0.0 already in `Cargo.lock` belongs to another crate and is not used.
- **Arrow.** One `arrow` 58 in the build. `cargo tree -p cubedriver -i arrow@58` must show the new `datafusion` depending on it, and no second arrow 5x may appear.
- **Names.**
  - db_type `federated`, added to `KNOWN_DB_TYPES` in `cubedriver/src/factory.rs` and `cubeconfig/src/data_source.rs`, and to `IMPLEMENTED_DB_TYPES` behind the feature.
  - Planner dialect: `("federated", Dialect::Postgres)` in `cubeplanner/src/dialect/mod.rs`. `DB_TYPE_DIALECTS` grows to 31, and the parse arm for `postgres` also accepts `federated`.
  - Federated data source name: `federated_name(slug) = format!("{}__federado", slug.replace('-', "_"))`.
  - Its source list variable: `CUBEJS_DS_<NAME>_FEDERATION_SOURCES` (built with `key_by_data_source("CUBEJS_FEDERATION_SOURCES", name)`), comma-separated connection names, sorted.
- **Memory.** `CUBEJS_FEDERATION_MEMORY_MB`, read from the process environment, default `1024`. It sets a DataFusion `FairSpillPool`/`GreedyMemoryPool` limit with no spill directory.
- **YAML of a federated cube.**
  - `data_source: <federated name>`.
  - Table references are `"conn"."schema"."table"`, each part quoted with `quote("postgres", …)`.
  - Member SQL is quoted as Postgres.
  - `meta: { federatedSources: [<sorted connection names>] }`.
  - A cube that is not federated produces exactly today's YAML, byte for byte.
- **Value rendering** (FederatedDriver results, matching the Postgres driver, `cubedriver/src/postgres/decode.rs`):
  - Int8/16/32 → JSON number; Int64 and UInt64 → string;
  - Decimal → string without exponent; Float → number (`NaN`/`inf` as Postgres renders them);
  - Bool → bool; Date32 → `"YYYY-MM-DD"`;
  - Timestamp → the same text as the Postgres driver's `format_timestamp`; Utf8 → string; null → null.
- **Messages** (server, Portuguese, exact):
  - source failure: `Federação: a conexão {conn} falhou ao ler {schema}.{table}: {erro}`;
  - unknown source: `Federação: a conexão {conn} não faz parte da organização`;
  - memory: `Federação: a consulta passou do limite de memória de {n} MB (CUBEJS_FEDERATION_MEMORY_MB)`;
  - any other DataFusion error: `Federação: {erro}`;
  - table on a foreign connection: `A conexão {ds} não é desta organização` (the existing text);
  - table whose connection no longer exists, at Build: `A tabela {schema}.{table} usa a conexão {ds}, que não existe mais`;
  - federated cube without access: `Permission denied: cube {cube} reads the connection {conn}, which is not available to you`.
- **UI copy** (English, exact):
  - table properties field `Connection`;
  - table card badge: the connection name, shown only when it differs from the model's;
  - cube badge `Multiple connections`;
  - missing connection badge `{name} (missing)`;
  - federated SQL hint `Federated SQL: name tables as "connection"."schema"."table"`;
  - Create in database groups headed `Connection {name}`.
- **Rules.**
  - `ModelTable.dataSource` absent means `Definition.dataSource`.
  - A table whose `dataSource` equals the model's is saved without the field, so old models round-trip unchanged.

## Review Focus

1. **Cube on one connection.** Its YAML and SQL must be identical to today's. Task 6 has a byte-equality regression test over the existing fixtures.
2. **Time filters with parameters.** The planner sends `$1::timestamptz` style parameters, and the filter must still reach the source, so the source table is not read whole. Task 2 tests the pushed SQL for a timestamp filter on Postgres, ClickHouse, SQLite and MySQL quoting; Task 3 runs one end to end.
3. **Source down during a query.** The error must name the connection and table, never hang past the existing query timeout, and not poison later queries. Tested in Task 3.
4. **A model edited back to one connection.** Its cubes return to the plain YAML on the next Build. Tested in Task 6.
5. **A user with access to only one of two source connections** is refused, with a message naming the missing connection, even when querying a member that reads only the allowed one. A federated cube counts as reading all its sources. Tested in Task 7.

---

### Task 1: Driver rows ↔ Arrow

**Files:**
- Create: `rust/cube/cubedriver/src/federation/convert.rs`
- Create: `rust/cube/cubedriver/src/federation/mod.rs` (module declarations only for now)
- Modify: `rust/cube/cubedriver/Cargo.toml` (feature, dependency); `rust/cube/cubedriver/src/lib.rs` (`#[cfg(feature = "federation")] pub mod federation;`)
- Test: `rust/cube/cubedriver/src/federation/convert.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Produces:
  - `pub fn arrow_type(generic: &GenericType) -> arrow::datatypes::DataType`;
  - `pub fn to_batch(schema: SchemaRef, rows: &[Row]) -> Result<RecordBatch>`, where each `Row` cell is a driver `serde_json::Value`;
  - `pub fn to_rows(batches: &[RecordBatch]) -> Result<(Vec<Column>, Vec<Row>)>`, rendering values as Global Constraints "Value rendering" says.
  - Use the `arrow` that `datafusion` re-exports (`datafusion::arrow`).

Mapping for `arrow_type`:
- `Int` → Int32, `Bigint` → Int64, `Double`/`Float` → Float64, `Boolean` → Boolean, `Date` → Date32;
- `Timestamp` → `Timestamp(Microsecond, None)`;
- `Decimal(Some((p, s)))` with p ≤ 38 → `Decimal128(p, s)`; `Decimal(None)` or p > 38 → Float64;
- `Text`, `String`, `HllPostgres`, `Other(_)` → Utf8.

`to_batch` parses driver values as follows:
- numbers or numeric strings into the numeric types;
- `"YYYY-MM-DD"` into dates;
- RFC 3339, `"YYYY-MM-DD HH:MM:SS[.fff]"` and `"YYYY-MM-DDTHH:MM:SS[.fff]"` into timestamps (with an offset, converted to UTC);
- for Utf8, objects and arrays as their JSON text.
- A value that does not parse into its column's type is an error naming the column and the value.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn generic_types_map_to_arrow() // each mapping above, incl. Decimal(Some((40,2))) → Float64
#[test] fn driver_rows_become_a_batch() // Int "7" and 7, Bigint "9007199254740993", Decimal "12.50",
                                         // Date "2026-11-28", Timestamp "2026-11-28 10:00:00.250" and
                                         // "2026-11-28T10:00:00-03:00" (== 13:00 UTC), json object → Utf8 text, nulls
#[test] fn a_bad_value_names_its_column() // Int column with "abc" → Err containing the column name and "abc"
#[test] fn batches_render_as_the_postgres_driver() // Int32 7 → 7, Int64 → "9007199254740993", Decimal128 → "12.50",
                                                   // Date32 → "2026-11-28", Timestamp → postgres format_timestamp text
```

- [ ] **Step 2:** Run `cargo test -p cubedriver --features federation federation::convert`. Expected: the build fails until the module exists.
- [ ] **Step 3:** Add the dependency and feature, then implement the three functions.
- [ ] **Step 4:** Run `cargo test -p cubedriver --features federation federation::convert`, `cargo build -p cubedriver --no-default-features` and `cargo tree -p cubedriver -i arrow@58`. Expected: tests PASS, the build succeeds, and the tree shows one arrow 58.
- [ ] **Step 5:** Commit `feat(driver): federation — driver rows to Arrow and back`.

### Task 2: Source table with pushdown

**Files:**
- Create: `rust/cube/cubedriver/src/federation/source.rs`
- Test: same file, `#[cfg(test)] mod tests`, with a fake `Driver` that records the SQL it receives and answers fixed rows. Reuse the test double pattern in `cubedriver/src/driver.rs` tests (`fn new(responses)`, `fn queries()`).

**Interfaces:**
- Consumes: Task 1 `arrow_type`, `to_batch`.
- Produces:
  - `pub struct SourceTable { connection: String, schema: String, table: String, driver: Arc<dyn Driver>, columns: Vec<Column> }`, which implements `datafusion::catalog::TableProvider`;
  - `pub fn pushdown_sql(driver: &dyn Driver, schema: &str, table: &str, columns: &[&str], filters: &[Expr], limit: Option<usize>) -> String`;
  - `pub fn translatable(expr: &Expr) -> bool`.

Rules:
- **Identifiers** are quoted with `driver.quote_identifier`. The FROM clause is `<q(schema)>.<q(table)>`, without the schema when it is empty, as SQLite's `main`-only tables have no schema. An empty projection selects `1`.
- **Translatable filters:** a column compared (`= <> < <= > >=`) with a literal; `IN (literals)`; `IS [NOT] NULL`; `LIKE` and `NOT LIKE` on a string literal; `BETWEEN` literals; and `AND`, `OR`, `NOT` over translatable filters. Literals are rendered inline:
  - strings with `'` doubled;
  - numbers as is;
  - booleans as `TRUE`/`FALSE`;
  - dates as `'YYYY-MM-DD'`;
  - timestamps as `'YYYY-MM-DD HH:MM:SS.ffffff'`;
  - casts of literals folded first (`'2026-01-01'::timestamptz` arrives as a timestamp literal after DataFusion's simplifier).
- **Everything else** is `TableProviderFilterPushDown::Unsupported`. Translatable filters are `Exact`.
- **The limit** is appended as `LIMIT n` via `driver.wrap_query_with_limit` only when DataFusion passes one, which it does only when no filter stayed above the scan.
- **`scan`** calls `driver.query(&sql, &[], &QueryOptions::default())`, converts the result with `to_batch` and returns a `MemoryExec`/`MemorySourceConfig` plan. A driver error becomes `DataFusionError::External` carrying exactly `Federação: a conexão {conn} falhou ao ler {schema}.{table}: {erro}`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn only_used_columns_and_translatable_filters_reach_the_source()
  // SELECT "a" FROM ... WHERE ("b" = 'x' AND "n" > 3)  — Postgres quoting via the fake driver's quote_identifier
#[test] fn timestamp_filters_are_pushed_for_each_quoting()
  // filter d >= TIMESTAMP '2026-01-01 00:00:00' with quote_identifier of PostgresDriver ("d"), ClickHouse (`d`),
  // SqliteDriver ("d") and MysqlDriver (`d`): the WHERE text equals the expected string for each
#[test] fn functions_stay_in_datafusion() // upper(b) = 'X' → translatable == false, Unsupported
#[test] fn a_limit_is_pushed_only_without_remaining_filters()
#[test] fn sqlite_tables_without_schema_have_no_prefix()
#[tokio::test] async fn a_failing_source_names_connection_and_table()
  // error text == "Federação: a conexão bossa falhou ao ler dfos.fibercable: <driver error>"
```

- [ ] **Step 2:** Run `cargo test -p cubedriver --features federation federation::source`. Expected: FAIL.
- [ ] **Step 3:** Implement `SourceTable`, `pushdown_sql` and `translatable`.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(driver): federation — source tables with column, filter and limit pushdown`.

### Task 3: FederatedDriver

**Files:**
- Modify: `rust/cube/cubedriver/src/federation/mod.rs`
- Modify: `rust/cube/cubedriver/src/factory.rs`: `KNOWN_DB_TYPES`, `IMPLEMENTED_DB_TYPES` (cfg), a `"federated"` arm that errors with `Federação: use FederatedDriver::new com as conexões de origem`, because it needs child drivers and is built by the server (Task 4). Also update the factory test `config_for` and `every_implemented_type_is_created_without_connecting`, skipping `federated` with that reason.
- Modify: `rust/cube/cubeconfig/src/data_source.rs` (`KNOWN_DB_TYPES`), `rust/cube/cubeplanner/src/dialect/mod.rs` (dialect mapping, length 31).
- Test: `rust/cube/cubedriver/tests/federation_live.rs` (new), gated on `CUBE_TEST_PG_URL` like the other live tests. It uses a temp-file SQLite plus the test Postgres.

**Interfaces:**
- Consumes: Task 2 `SourceTable`.
- Produces:
  - `pub type ChildFactory = Arc<dyn Fn(String) -> BoxFuture<'static, Result<Arc<dyn Driver>>> + Send + Sync>`;
  - `pub struct FederatedDriver`;
  - `FederatedDriver::new(config: DriverConfig, sources: Vec<String>, children: ChildFactory, memory_mb: usize) -> Self`;
  - `pub fn memory_mb_from_env() -> usize` (reads `CUBEJS_FEDERATION_MEMORY_MB`, default 1024);
  - `impl Driver for FederatedDriver` with:
    - `query`;
    - `test_connection` (tests every source and names the first failure);
    - `quote_identifier` (Postgres style);
    - `to_generic_type` (from Arrow types);
    - `tables_schema` (the union of the sources, schema key `"<conn>.<schema>"`);
    - `read_only` → true;
    - `release` (releases the children it made).

`query(sql, params, _)`:
1. Parse with DataFusion (`SessionContext::state().create_logical_plan` needs the tables registered first). Collect table references with `datafusion::sql::resolve::resolve_table_references` or the equivalent in the chosen release.
2. For each reference:
   - three parts: `catalog` = connection, `schema`, `table`;
   - a connection not in `sources` → `Federação: a conexão {conn} não faz parte da organização`.
3. Build the child driver once per connection per `FederatedDriver`, caching it, and read the table's columns with `table_column_types` (or `tables_schema` when that is unsupported). Register a `MemoryCatalogProvider`/`MemorySchemaProvider` with the `SourceTable`s.
4. Bind `params` as `$1..$n` string `ScalarValue::Utf8` placeholders (`with_param_values`), run the plan, and `to_rows` the batches.
5. Errors:
   - a memory-pool error → the memory message;
   - an error from step 2 or `SourceTable` → passed through as is;
   - anything else → `Federação: {erro}`.
6. A fresh `SessionContext` per query, with `RuntimeEnv` memory limit `memory_mb * 1024 * 1024`, so a failure leaves no state behind.

Functions the planner's Postgres SQL uses that DataFusion lacks are registered as UDFs here. At least `date_trunc` with the planner's granularity strings and `AT TIME ZONE`, if the parser does not support it. The live test drives the list: every granularity in the test must run.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/federation_live.rs
#[tokio::test] async fn joins_sqlite_with_postgres()
  // sqlite file: fibercable(id TEXT, manufacturer TEXT, fiber_count INTEGER, manufacturing_date TEXT) 4 rows;
  // postgres schema fed_test: fiberconnection(id TEXT, insertion_loss_db DOUBLE PRECISION) 3 matching rows;
  // SELECT c.manufacturer, count(*), sum(f.insertion_loss_db) FROM "lite"."main"."fibercable" c
  //   JOIN "pg"."fed_test"."fiberconnection" f ON f.id = c.id GROUP BY 1 ORDER BY 1  == hand-computed rows
#[tokio::test] async fn time_granularities_run()
  // date_trunc('day'|'week'|'month'|'quarter'|'year', CAST(c.manufacturing_date AS TIMESTAMP)) with a $1 timestamptz filter
#[tokio::test] async fn a_down_source_names_itself_and_does_not_hang()
  // child factory for "pg" points at port 1: Err text starts "Federação: a conexão pg falhou ao ler", within 30 s;
  // the next query on "lite" alone still succeeds
#[tokio::test] async fn foreign_connections_are_refused() // "outra"."s"."t" → "Federação: a conexão outra não faz parte da organização"
#[tokio::test] async fn memory_limit_is_a_clear_error() // memory_mb = 1, cross join of two 50k-row tables → memory message
```

- [ ] **Step 2:** Run `env -i HOME=$HOME PATH=$PATH CUBE_TEST_PG_URL=… cargo test -p cubedriver --features federation --test federation_live`. Expected: FAIL.
- [ ] **Step 3:** Implement `FederatedDriver`, the factory, the config and the planner entries.
- [ ] **Step 4:** Run the same command plus `cargo test -p cubedriver -p cubeplanner -p cubeconfig`. Expected: PASS, including the dialect length and factory tests.
- [ ] **Step 5:** Commit `feat(driver): FederatedDriver — DataFusion over the connections' own drivers`.

### Task 4: Federated data sources in the server

**Files:**
- Create: `rust/cube/cubeserver/src/rbac/federation.rs` (+ `pub mod federation;` in `rbac/mod.rs`)
- Modify:
  - `rust/cube/cubeserver/src/rbac/bootstrap.rs`: `ImportReport` gains the federated entries;
  - `rust/cube/cubeserver/src/main.rs`: they are declared along with RBAC's data sources;
  - `rust/cube/cubeserver/src/orchestrator_adapter.rs`: `declared()` adds the federated names to `CUBEJS_DATASOURCES` and `db_types`, and `driver_factory` builds a `FederatedDriver` for db_type `federated`.

**Interfaces:**
- Consumes: Task 3 `FederatedDriver::new`, `ChildFactory`, `memory_mb_from_env`.
- Produces:
  - `pub fn federated_name(slug: &str) -> String` (Global Constraints);
  - `pub fn federated_sources(connections: &[(String /*connection*/, String /*org slug*/)]) -> BTreeMap<String /*federated name*/, Vec<String /*sorted connections*/>>`, covering only organizations with at least one connection;
  - `pub fn federation_env(sources: &BTreeMap<String, Vec<String>>) -> HashMap<String, String>`, which emits `CUBEJS_DS_<NAME>_DB_TYPE=federated` and `..._FEDERATION_SOURCES=a,b`.
- Where the pairs come from: the store's connections with their organization slugs, from `connections` and `organizations` (`store.organization_slugs()` already exists).
- **No recursion.** `driver_factory` is the `ChildFactory` for the children. A federated name listed as a source is ignored: the list only ever holds plain connections.
- The process already restarts after a connection is added or removed (`restart_if_enabled`), so start-up declaration is enough.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn every_organization_with_connections_has_one_federated_source()
  // [("bossa","bossa"),("bossa_sfdb","bossa"),("sofiadb","digital")] →
  // {"bossa__federado": ["bossa","bossa_sfdb"], "digital__federado": ["sofiadb"]}
#[test] fn hyphens_become_underscores() // federated_name("minha-org") == "minha_org__federado"
#[test] fn the_env_declares_type_and_sources() // CUBEJS_DS_BOSSA__FEDERADO_DB_TYPE=federated, ..._FEDERATION_SOURCES=bossa,bossa_sfdb
#[tokio::test] async fn the_driver_factory_builds_a_federated_driver() // in orchestrator_adapter tests, with a declared federated entry
```

- [ ] **Step 2:** Run `cargo test -p cubeserver rbac::federation orchestrator_adapter`. Expected: FAIL.
- [ ] **Step 3:** Implement the federated entries and the factory arm.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(server): one federated data source per organization`.

### Task 5: A table's own connection in the model (server)

**Files:**
- Modify: `rust/cube/cubeserver/src/rbac/cube_model.rs`:
  - `ModelTable.data_source: Option<String>`;
  - `pub fn table_connection<'a>(def: &'a Definition, t: &'a ModelTable) -> &'a str`;
  - `pub fn connections(def: &Definition) -> BTreeSet<String>`, the model's connection plus every table's;
  - `validate_types(def, db_type_of: &dyn Fn(&str) -> Option<String>)`, which checks each draft with its table's dialect.
- Modify: `rust/cube/cubeserver/src/rbac/ddl.rs`: `create_plan` is called per connection with that connection's tables only. Add `pub fn create_plan_by_connection(def, db_type_of) -> Result<Vec<(String /*connection*/, Vec<Statement>, Vec<String>)>, String>`, ordered by connection name.
- Modify: `rust/cube/cubeserver/src/rbac/handlers/cube_models.rs`:
  - save and validate: every connection in `connections(def)` must be in `connections_of_organization(org)`, else the existing message;
  - create-tables preview and run: per connection, each under `WRITE`, reading that connection's schema;
  - the response lists statements grouped as `[{ "dataSource", "statements", "notes" }]`.
- Test: the existing `#[cfg(test)]` modules of these files.

**Interfaces:**
- Produces: `table_connection`, `connections` and `create_plan_by_connection` (used by Task 6), and the grouped create-tables response (used by Task 8).

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_table_without_connection_uses_the_models()
#[test] fn the_models_own_connection_is_not_written_on_its_tables() // serde round trip of an old definition is identical
#[test] fn drafts_are_checked_with_their_connections_dialect() // a ClickHouse type on a SQLite table → Err; on a ClickHouse table → Ok
#[test] fn create_in_database_is_planned_per_connection() // 2 drafts on 2 connections → 2 groups, each in its dialect
#[tokio::test] async fn a_table_on_another_organizations_connection_is_refused() // handler test with the fake store
```

- [ ] **Step 2:** Run `cargo test -p cubeserver rbac::cube_model rbac::ddl rbac::handlers::cube_models`. Expected: FAIL.
- [ ] **Step 3:** Implement the field, the helpers and the per-connection handlers.
- [ ] **Step 4:** Run the same command. Expected: PASS, including every existing test.
- [ ] **Step 5:** Commit `feat(model): each table can come from its own connection`.

### Task 6: Build federated cubes

**Files:**
- Modify: `rust/cube/cubeserver/src/rbac/cube_model.rs`. `build_all(name, model_id, def, sources: &BuildSources)` replaces the `columns, db_type` pair; `shape` and `joined` take a `&CubeTarget`.
- Modify: `rust/cube/cubeserver/src/rbac/handlers/cube_models.rs`. The Build reads `data_source_schema` for every connection in `connections(def)` (missing connection → `A tabela {schema}.{table} usa a conexão {ds}, que não existe mais`), and passes `federated: federated_name(org slug)`.

**Interfaces:**
- Consumes: Task 4 `federated_name`; Task 5 `table_connection`, `connections`.
- Produces:

```rust
pub struct BuildSources {
    pub columns: HashMap<String, cubedriver::DatabaseStructure>, // by connection
    pub db_types: HashMap<String, String>,                     // by connection
    pub federated: String,                                     // the organization's federated data source
}
pub struct CubeTarget { pub data_source: String, pub db_type: String, pub sources: BTreeSet<String> }
pub fn cube_targets(def: &Definition, sources: &BuildSources) -> Vec<CubeTarget> // index-aligned with def.cubes
```

**`cube_targets`:**
- Union the cubes over `cube_joins`, so each group is a connected component.
- A component's `sources` is the union of `table_connection` over every table its cubes read. For an `sql` cube, that is the model's connection unless the cube's tables say otherwise.
- One source → `CubeTarget { data_source: that, db_type: its type, sources }`.
- More than one → `CubeTarget { data_source: federated, db_type: "federated", sources }`.

**For a federated target:**
- quoting uses `quote("postgres", …)`;
- table references are `"conn"."schema"."table"`;
- columns are looked up in `columns[table_connection]`;
- the cube mapping gets `meta: {federatedSources: [...]}` after `data_source`.
- `"default"` is still omitted as today.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn single_connection_models_build_exactly_as_before()
  // every existing build_all fixture in this file: output strings equal to the pre-change expectations (keep them literal)
#[test] fn a_cube_over_two_connections_is_federated()
  // fibercable on bossa_sfdb (clickhouse), fiberconnection on bossa (sqlite), joined cube →
  // data_source: bossa__federado, sql with "bossa_sfdb"."dfos"."fibercable" … "bossa"."dfos"."fiberconnection",
  // meta.federatedSources == ["bossa", "bossa_sfdb"]
#[test] fn cube_joins_spread_federation_to_the_component() // A(sqlite) —cube_join— B(federated) → both federated; C alone stays sqlite
#[test] fn a_model_back_on_one_connection_builds_plain_again()
#[test] fn a_table_on_a_removed_connection_fails_the_build() // exact message
```

- [ ] **Step 2:** Run `cargo test -p cubeserver rbac::cube_model rbac::handlers::cube_models`. Expected: FAIL.
- [ ] **Step 3:** Implement `BuildSources`, `CubeTarget`, `cube_targets` and the federated shaping.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(model): cubes over several connections build on the federated data source`.

### Task 7: Permission over every source connection

**Files:**
- Modify: `rust/cube/cubeserver/src/planner_adapter.rs`. `DataSources` gains `federated: HashMap<String /*cube*/, BTreeSet<String>>`, read from `cube.meta.federatedSources` in `load`. Add `pub fn federated_sources_of_cube(&self, cube: &str) -> Option<&BTreeSet<String>>`.
- Modify: `rust/cube/cubeserver/src/rbac/enforce.rs` (the member loop at ~370, and the cube check at ~629).

**Interfaces:**
- Consumes: Task 6's `meta.federatedSources`.

**Rule:**
- For a member of a cube with federated sources, `allowed_here` = every source in `allowed`.
- The first missing source gives `Permission denied: cube {cube} reads the connection {conn}, which is not available to you`.
- The federated data source name itself is never required in `allowed`.
- Cubes without the meta keep today's check.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_federated_cube_needs_every_source() // allowed {bossa} on cube over {bossa, bossa_sfdb} → that exact message naming bossa_sfdb
#[test] fn access_to_all_sources_is_enough() // allowed {bossa, bossa_sfdb} → Ok, without bossa__federado in allowed
#[test] fn plain_cubes_keep_todays_check()
```

- [ ] **Step 2:** Run `cargo test -p cubeserver rbac::enforce planner_adapter`. Expected: FAIL.
- [ ] **Step 3:** Implement the federated check.
- [ ] **Step 4:** Run `cargo test -p cubeserver`. Expected: PASS, the whole crate.
- [ ] **Step 5:** Commit `feat(rbac): a federated cube needs access to each connection it reads`.

### Task 8: Playground — tables from several connections

**Files:** `packages/cubejs-playground/src/pages/Schema/models/`
- Modify `modelGraph.ts`:
  - `ModelTable.dataSource?: string`;
  - `export function tableConnection(def, t): string`;
  - `addTable` and `addDraftTable` no longer refuse another connection. They set `dataSource` on the new table when it differs from `def.dataSource`, and set `def.dataSource` when the model has no tables;
  - `removeTable` keeps `def.dataSource` while tables remain;
  - `export function setTableConnection(def, alias, ds): ModelDefinition`, which drops the field when `ds === def.dataSource`;
  - `export function cubeConnections(def, cube): string[]`, which follows `cubeJoins` components like the server's `cube_targets`.
- Modify `ModelEditor.tsx`: the columns lookup at ~483 uses `tables?.[tableConnection(def, t)]`, and the dialect lookup at ~493 becomes per table (`dialects[tableConnection(def, t)]`), passed where the dialect is used today.
- Modify `validate.ts`: draft type checks use each table's dialect.
- Modify:
  - `TableProperties.tsx`: field `Connection`, a select over the organization's connections, calling `setTableConnection`;
  - `TableNode.tsx`: header badge with the connection name when it differs from the model's;
  - `CubeNode.tsx`: badge `Multiple connections` when `cubeConnections(def, cube).length > 1`;
  - `TableNode.tsx` again: when the table's connection is not among the organization's connections, the badge reads `{name} (missing)` in the destructive color;
  - `CubeProperties.tsx`: for an `sql` cube with more than one connection in its component, the hint `Federated SQL: name tables as "connection"."schema"."table"`;
  - `CreateTablesDialog.tsx`: renders the grouped response from Task 5, one section headed `Connection {name}` per group.
- Test: `src/__tests__/model-editor.test.ts`, `model-graph.test.ts`, `model-validate.test.ts`, `model-cubes.test.ts`.

**Interfaces:**
- Consumes: Task 5 grouped create-tables response `[{ dataSource, statements, notes }]`.

- [ ] **Step 1: Write the failing tests**

```ts
it('adds a table from another connection to the same model') // dataSource set on that table only
it('drops the table connection when it equals the model one')
it('checks a draft with its own connection dialect')
it('marks a cube over two connections, and its cube-join component')  // cubeConnections → ['bossa','bossa_sfdb']
it('shows the Multiple connections badge and the table connection badge')
it('groups Create in database by connection') // headings 'Connection bossa', 'Connection bossa_sfdb'
it('marks a table whose connection no longer exists') // badge 'bossa_old (missing)'
```

- [ ] **Step 2:** Run `cd packages/cubejs-playground && npx vitest run src/__tests__/model-`. Expected: FAIL.
- [ ] **Step 3:** Implement the changes listed above.
- [ ] **Step 4:** Run `npx vitest run` and `npx tsc --noEmit -p .`. Expected: PASS. The two existing oxlint no-shadow errors in `OrganizationDropPanel.tsx` are known and not this task's.
- [ ] **Step 5:** Commit `feat(playground): model tables from several connections`.

### Task 9: Deploy and live check

**Files:** none in the repo. The runtime is `/root/cube-rust`.

Read the `.env` admin password without printing it. Never touch the user's real models: create a throwaway model `federacao_teste` in organization bossa through the API, and delete it at the end.

- [ ] **Step 1:** Back up, build and install, following the deploy flow:
  - `cube-server.bak-<date>-federation` and `playground.bak-<date>-federation`;
  - `cargo build --release -p cubeserver --bin cube-server`, copy to `.new` and `mv -f`;
  - `vite build`, then `install-playground.sh`;
  - `./start-all.sh restart`.
  - Expected: `/readyz` 200, and the log lists `bossa__federado`.
- [ ] **Step 2:** Through the API, create `federacao_teste` with `dfos.fibercable` on `bossa_sfdb` (ClickHouse) joined to `fiberconnection` on `bossa` (SQLite, seeded earlier with 24 matching ids), plus one joined cube. Build it. Expected: the built YAML has `data_source: bossa__federado`.
- [ ] **Step 3:** Run `/v1/load` with `count` by `fibercable_manufacturer` on the new cube. Expected: 200 and rows. Compare the total count with a direct count on each side.
- [ ] **Step 4:** Delete `federacao_teste` and its built files. Confirm that the `bossa` model is unchanged (same `version`, same definition hash as before Step 2).
- [ ] **Step 5:** Report the results. No commit: this task only deploys and checks. Push only when the user says "pode fazer o push".
