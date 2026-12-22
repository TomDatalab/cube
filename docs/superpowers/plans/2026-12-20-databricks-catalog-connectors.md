# Databricks catalog connectors Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add every connector of the Databricks Lakeflow Connect catalog that is missing (about 76): SaaS, security and audit logs, streaming, and GCS. Each one is read-only and shows up in Data Source.

**Architecture:** A generic REST engine, `files::rest`, implements the existing `files::Remote`. A connector is an entry of a JSON catalog, `connectors.json`. Each table is fetched into an NDJSON file, and DuckDB reads those files through `FilesDriver`. The few cases that do not fit the catalog are handled by hooks in `rest/special.rs`. The frontend reads a copy of the catalog.

**Tech Stack:** Rust (cubedriver, reqwest, serde, rskafka, hmac and sha2, jsonwebtoken), React/TS (playground), vitest.

**Spec:** docs/superpowers/specs/2026-12-20-databricks-catalog-connectors-design.md

## Global Constraints
- Build offline: use only crates already in Cargo.lock.
- Read-only: never ack, commit, delete or write on a source.
  - Pub/Sub messages are released with ack deadline 0.
  - RabbitMQ uses `ack_requeue_true`.
  - Kafka reads without a consumer group.
- Env vars are `CUBEJS_DB_<ID>_<KEY>`, plus `_MAX_ROWS` (default 100000), `_REFRESH_MINUTES` (default 60) and `_DAYS` (default 30).
- Placeholders are written `${name}`. GraphQL text uses braces, which is why `{name}` is not used.
- Errors never print secrets.

## Review Focus
1. A next-page cursor that repeats, or a `more` flag that stays true: paging must stop, not loop.
2. Path placeholder values with `/`, spaces or `#`, such as the RabbitMQ vhost `/`: they must be percent-encoded.
3. A 401 halfway through paging must refresh the token once and go on. A second 401 must fail with a clear message.
4. Nested objects and arrays in records must flatten to stable columns, so DuckDB never sees conflicting types for one key.
5. A rotated OAuth refresh token (Xero, QuickBooks, Zoho) must survive a server restart.

### Task 1: Engine (catalog types, templates, auth, paging, fan-out, flatten) + tests on MockServer
### Task 2: Special hooks (edgegrid, sigv4/Kinesis, Kafka, Pub/Sub release, Pulsar peek, CrowdStrike stream, Amplitude export)
### Task 3: The catalog: all connectors + validation test + per-connector smoke test
### Task 4: Registration (factory, cubeconfig, planner dialects, cubeserver connectors list), GCS through the S3 driver
### Task 5: Frontend (catalog copy, generated forms, monogram logos, categories) + tests
### Task 6: Build, back up, deploy, live check that the forms show and a connection test fails cleanly without credentials
