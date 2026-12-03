# Conectores Oracle, MySQL, YouTube e GA4 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Oracle and MySQL verified against real local databases; new `ga4` and `youtube` connectors that materialize Google API reports into local Parquet served by DuckDB.

**Architecture:** Oracle/MySQL: run the existing env-gated integration suites against Docker containers and fix what fails. Google: a shared `cubedriver/src/google/` module (auth, HTTP, Parquet store, DuckDB views, hourly background refresh with the previous files answering) plus one submodule per connector; each driver is a `DuckDbDriver` with views over the Parquet files, like `MinioDriver`'s catalogs.

**Tech Stack:** Rust, tokio, reqwest, DuckDB (COPY to Parquet), existing `bigquery::auth` (`ServiceAccount`, `TokenProvider`), React playground (`env-vars-db-map.tsx`).

**Spec:** `docs/superpowers/specs/2026-12-01-conectores-oracle-mysql-youtube-ga-design.md`

## Global Constraints

- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo … -j 4` from `rust/cube`; never `cargo fmt` the workspace (`rustfmt --edition 2021 <file>` on touched files only).
- Tests never call Google: in-process fake HTTP servers; every Google base URL is overridable (`CUBEJS_DB_GA4_API_URL`, `CUBEJS_DB_YOUTUBE_API_URL`, `CUBEJS_DB_YOUTUBE_ANALYTICS_URL`, token URI from the account JSON / `CUBEJS_DB_GOOGLE_TOKEN_URL`).
- Secrets (service-account JSON, API key, client secret, refresh token) never appear in logs, errors or `Debug` output.
- Refresh at most every 1 h per connection (`GOOGLE_REFRESH_TTL = 3600 s`); a failed refresh keeps the previous Parquet and logs a warning.
- GA4: first fetch `CUBEJS_DB_GA4_DAYS` days (default 90), later only the last 3 days, merged by `date` (replace those dates).
- Cache dir `CUBEJS_GOOGLE_CACHE_DIR`, default `<server cwd>/google-cache`, one subdirectory per connection = hex SHA-256 of the non-secret config (type + property id / channel ids).
- Schemas: `ga4` and `youtube`. Cargo features `ga4` and `youtube`, both in `cubedriver` default features; db types `"ga4"` and `"youtube"` in `KNOWN_DB_TYPES` and `IMPLEMENTED_DB_TYPES`.
- No new C libraries.
- Never touch the user's real data sources/models; live checks use local containers or mocks only.

## Review Focus

- A table not fetched yet (first refresh running or failed): no view, no error; tree and queries for other tables still answer.
- Google answers 403 (service account not added to the property / API not enabled): `test_connection` returns the Google message; the refresh logs it without secrets.
- GA4 report with more rows than one page (`limit`/`offset`, `rowCount`): every row stored once.
- YouTube channel with more than 50 videos (playlistItems pagination): every video once; `videos.list` batched by 50 ids.
- `video_stats` keeps one row per (video_id, collected_date); a second refresh the same day replaces that day's rows instead of duplicating.

---

### Task 1: Oracle and MySQL against real databases

**Files:**
- Modify (only if a test fails): `rust/cube/cubedriver/src/mysql/*.rs`, `rust/cube/cubedriver/src/oracle/*.rs`
- Test: `rust/cube/cubedriver/tests/mysql_integration.rs`, `rust/cube/cubedriver/tests/oracle_integration.rs`, new `rust/cube/cubedriver/tests/factory_env_live.rs`

**Interfaces:** none new.

- [ ] **Step 1:** Start `docker start cubedriver-mysql` (image `mysql:8`; inspect its env/ports with `docker inspect` to build the URL) and `docker run -d --name cubedriver-oracle -p 16901:1521 -e ORACLE_PASSWORD=oracle -e APP_USER=cube -e APP_USER_PASSWORD=cube_pw gvenzl/oracle-free:23-slim`; wait until each accepts connections.
- [ ] **Step 2:** Run `CUBEJS_TEST_MYSQL_URL=… cargo test -j 4 -p cubedriver --test mysql_integration` and `CUBEJS_TEST_ORACLE_URL='oracle://cube:cube_pw@127.0.0.1:16901/FREEPDB1' cargo test -j 4 -p cubedriver --test oracle_integration`. Record pass/fail per test in the report.
- [ ] **Step 3:** Add `factory_env_live.rs` (skips unless both URLs set): builds each driver through `DriverFactory::create_with_env` from `CUBEJS_DB_TYPE/HOST/PORT/NAME/USER/PASS` (the path the connection form uses), then `test_connection()`, creates a table with columns int, decimal(10,2), varchar, date, timestamp, nullable int, inserts one row with a NULL, asserts `query` returns the values and `tables_schema()` lists the table with its columns.
- [ ] **Step 4:** Fix every failure at its root in the driver, with a unit test where one fits. If a failure is environmental (image, network), say so in the report instead of changing code.
- [ ] **Step 5:** All three suites green; commit `test(drivers): MySQL and Oracle checked against real databases` (plus `fix(…)` commits for fixes).

### Task 2: Google common module and the `ga4` connector

**Files:**
- Create: `rust/cube/cubedriver/src/google/mod.rs` (store + refresh + views), `google/auth.rs` (OAuth refresh-token provider; service account re-exported from `bigquery::auth`), `google/ga4.rs`, `google/tests.rs`
- Modify: `cubedriver/Cargo.toml` (features `ga4 = ["duckdb", "dep:reqwest"…]` as the crate's other features do), `cubedriver/src/lib.rs`, `cubedriver/src/factory.rs`
- Modify: `packages/cubejs-playground/src/shared/env-vars-db-map.tsx` (+ `src/img/db/ga4.svg`)

**Interfaces (Produces):**
- `pub trait GoogleSource: Send + Sync + 'static { fn schema(&self) -> &'static str; fn tables(&self) -> &'static [&'static str]; async fn fetch(&self, table: &str, store: &TableStore) -> Result<()>; async fn probe(&self) -> Result<()>; }` (async_trait).
- `pub struct TableStore` in `google/mod.rs`: `fn parquet(&self, table) -> PathBuf`; `async fn write(&self, table, columns: &[(&str, &str)] /* name, DuckDB type */, rows: Vec<Vec<serde_json::Value>>) -> Result<()>` (temp file + rename); `async fn merge_by(&self, table, key_column: &str, columns, rows) -> Result<()>` (keeps existing rows whose key is not among the new rows' keys).
- `pub struct GoogleDriver<S: GoogleSource>`: implements `Driver` by delegating to an inner `DuckDbDriver`; `ensure_views` creates `CREATE OR REPLACE VIEW <schema>.<table> AS SELECT * FROM read_parquet('<file>')` for files that exist; starts a background refresh when the newest file is older than `GOOGLE_REFRESH_TTL` (one refresh at a time per cache dir, process-wide); `test_connection` calls `S::probe`.
- `pub struct Ga4Config { property_id, credentials: ServiceAccount, days: u32, api_url, cache_dir }`, `Ga4Config::from_env_source(DriverConfig, &dyn EnvSource) -> Result<Self>`.
- Factory: `"ga4" => GoogleDriver::new(Ga4Source::new(Ga4Config::from_env_source(config, env)?))`.

- [ ] **Step 1: Tests first** (`google/tests.rs`, fake server answering `POST {api}/v1beta/properties/{id}:runReport` and the token URI):
  - `ga4_fetches_every_table`: after one refresh, `tables_schema()` lists schema `ga4` with `daily, pages, traffic_sources, events, geo, devices`, and `SELECT sum(sessions) FROM ga4.daily` equals the fake's total.
  - `ga4_pages_through_rows`: fake returns `rowCount: 25` with `limit` honoured at 10: 25 rows stored.
  - `ga4_second_refresh_fetches_three_days_and_merges`: first request's `dateRanges.startDate` = `90daysAgo`; second = `3daysAgo`; changed values for the last 3 dates replace, older dates kept.
  - `ga4_403_reaches_test_connection`: fake 403 `{"error":{"message":"User does not have sufficient permissions"}}` → `test_connection` Err containing that message; no secret in the error string.
  - `ga4_failed_refresh_keeps_previous`: refresh ok, then fake 500 → Parquet bytes unchanged, query still answers.
  - `ga4_config_rejects_missing_property_and_bad_json`, `ga4_debug_hides_credentials`.
- [ ] **Step 2:** Run `cargo test -j 4 -p cubedriver google` → FAIL (module missing).
- [ ] **Step 3:** Implement as per Interfaces. GA4 request per table: `dimensions` and `metrics` exactly as the spec's table list (`conversions` → metric `keyEvents`, column name `conversions`), `limit` 100000 with offset paging, `date` parsed `YYYYMMDD` → DATE. Env keys: `CUBEJS_DB_GA4_PROPERTY_ID`, `CUBEJS_DB_GA4_CREDENTIALS` (raw JSON or base64), `CUBEJS_DB_GA4_DAYS`, `CUBEJS_DB_GA4_API_URL` (default `https://analyticsdata.googleapis.com`), read through `env_key` like `MinioConfig`. Scope `https://www.googleapis.com/auth/analytics.readonly`.
- [ ] **Step 4:** UI: entry `{ title: 'Google Analytics 4', driver: 'ga4' }` with settings Property ID, Service account JSON, Days of history (90), and instructions "Add the service account's e-mail as Viewer in the GA4 property (Admin → Property access management). Data refreshes every hour."; simple SVG logo.
- [ ] **Step 5:** `cargo test -j 4 -p cubedriver google` and `-p cubeserver connectors` green; clippy no new warnings in touched files; commit `feat(drivers): Google Analytics 4 connector`.

### Task 3: The `youtube` connector

**Files:**
- Create: `rust/cube/cubedriver/src/google/youtube.rs`; tests appended to `google/tests.rs`
- Modify: `Cargo.toml` (feature `youtube`), `lib.rs`, `factory.rs`, `env-vars-db-map.tsx` (+ `img/db/youtube.svg`)

**Interfaces:**
- Consumes: `GoogleSource`, `TableStore`, `GoogleDriver`, `google::auth::RefreshTokenProvider { fn new(client_id, client_secret, refresh_token, token_url, reqwest::Client); async fn access_token(&self) -> Result<String> }` (from Task 2's `google/auth.rs`).
- Produces: `YoutubeConfig { api_key, channel_ids: Vec<String>, oauth: Option<(client_id, client_secret, refresh_token)>, api_url, analytics_url, token_url, cache_dir }` with `from_env_source`; factory `"youtube"`.

- [ ] **Step 1: Tests first** (fake server for `/youtube/v3/channels`, `/playlistItems`, `/videos`, `/v2/reports`):
  - `youtube_public_tables`: tables `channels, videos, video_stats`; no OAuth → no `channel_daily`/`video_daily`.
  - `youtube_pages_videos`: 120 uploads across 3 `playlistItems` pages → 120 rows in `videos`; `videos.list` requests carry at most 50 ids.
  - `youtube_stats_one_row_per_day`: two refreshes the same day → `video_stats` has one row per video (merge key `collected_date`); a refresh "tomorrow" (injectable clock) adds rows.
  - `youtube_analytics_with_oauth`: with OAuth set, `channel_daily` and `video_daily` filled from `/v2/reports` (`ids=channel==MINE`, metrics as the spec), token from refresh-token grant.
  - `youtube_bad_key_reaches_test_connection`, `youtube_debug_hides_secrets`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement: uploads playlist from `channels.contentDetails.relatedPlaylists.uploads`; `duration` ISO-8601 → seconds; Analytics range from channel `publishedAt` capped at 365 days on first fetch, then last 7 days merged by `day`. Env keys `CUBEJS_DB_YOUTUBE_API_KEY`, `CUBEJS_DB_YOUTUBE_CHANNEL_IDS`, `CUBEJS_DB_YOUTUBE_CLIENT_ID`, `CUBEJS_DB_YOUTUBE_CLIENT_SECRET`, `CUBEJS_DB_YOUTUBE_REFRESH_TOKEN`, URL overrides as in Global Constraints. Scope `https://www.googleapis.com/auth/yt-analytics.readonly`.
- [ ] **Step 4:** UI entry `YouTube` with those settings and instructions (API key for public data; client id/secret/refresh token of the channel owner for Analytics; refresh every hour).
- [ ] **Step 5:** Tests green, clippy clean in touched files; commit `feat(drivers): YouTube connector`.
