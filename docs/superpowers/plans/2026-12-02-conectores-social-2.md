# Conectores social 2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Five more connectors on the existing API engine: `gbp`, `threads`, `whatsapp`, `pinterest`, `microsoftads`.

**Architecture:** One `ApiSource` per platform in `cubedriver/src/api/`, each implementing the full engine contract (tables, fetch, probe, entities, verify_entity, credential_fingerprint, entity_scope, denies_access, legacy_rows — copy the shape of `linkedin.rs`/`tiktok.rs`), with fake-server tests in `<name>_tests.rs`, gate tests through the shared macros in `api/gate_tests.rs`, and a playground form entry.

**Tech Stack:** Rust, tokio, reqwest, DuckDB/Parquet, React playground.

**Spec:** `docs/superpowers/specs/2026-12-02-conectores-social-2-design.md`

## Global Constraints

- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo … -j 4` from `rust/cube`; never `cargo fmt` the workspace. Disk is tight (~30 GB free): delete nothing outside `rust/cube/target/debug/incremental`; build only `-p cubedriver --lib` tests.
- Tests never call real platforms; base URL `CUBEJS_DB_<TYPE>_API_URL` and, where versions apply, `CUBEJS_DB_<TYPE>_API_VERSION` are overridable. Before writing tests, confirm the current endpoints, field and metric names from the platform's official docs (web search allowed) and note the source URL in the report.
- Secrets never in logs/errors/Debug; credential fingerprint = SHA-256 of key material only.
- Health check never calls the platform; `test_connection` does, within 30 s.
- A failed fetch keeps previous rows; a failing entity does not drop the others' rows; snapshots replaced whole per entity; daily tables use `replace_range`/merge per (entity, date) within the re-fetch window.
- At most 4 concurrent calls (`api::http`); rate-limit answers retried up to 3 times and marked `[rate limited]` so they never count as refusals.
- `refresh_ttl` 6 h for all five.
- Every entity passes the engine's credential gate with its own light read; `denies_access` recognises the platform's auth refusals; gate tests added for the new type through the `api/gate_tests.rs` macros (rotation, foreign principal, add/remove entity, expiry/revocation, concurrent adoption, quota).
- Rotating refresh tokens (Threads, Pinterest, Microsoft) persist in `<api cache root>/.secrets/<hash>/` 0600 like TikTok's, never inside an entity dir.
- Register each db type in cubedriver `KNOWN_DB_TYPES`/`IMPLEMENTED_DB_TYPES`/`create_with_env`, cubeconfig `KNOWN_DB_TYPES`, cubeplanner `DB_TYPE_DIALECTS` (DuckDb); Cargo feature per connector in `cubedriver` defaults, depending on `api`.
- Form entries in `packages/cubejs-playground/src/shared/env-vars-db-map.tsx` with SVG logos in `src/img/db/`; secret env names must match `isSecretSetting` (end in `KEY`/`TOKEN`/`SECRET` or contain `CREDENTIAL`).
- No new C libraries (a pure-Rust `zip` with deflate only is allowed for Microsoft Ads).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

- Pagination for each platform's cursor (`nextPageToken`, `paging.next`/`after`, Pinterest `bookmark`) stores every row once (≥3 pages test per connector).
- Money: Pinterest `*_IN_MICRO_DOLLAR` ÷ 1e6; Microsoft spend as decimal; currency column where given.
- Microsoft Ads async report: poll until `Success`, bounded wait (fail that chunk after the limit, keep old rows), zip with one CSV, header/footer lines of the CSV handled.
- Threads/Pinterest/Microsoft refresh-token rotation survives a restart (new token read back from `.secrets`).
- A location/WABA/account without data for a day produces no fake zero rows unless the API returns zero.

---

### Task 1: `gbp` (Google Business Profile)

**Files:** `api/gbp.rs`, `api/gbp_tests.rs`. OAuth via `api::auth::RefreshTokenProvider` (scope `https://www.googleapis.com/auth/business.manage`).

**Config:** `CUBEJS_DB_GBP_CLIENT_ID`, `CUBEJS_DB_GBP_CLIENT_SECRET`, `CUBEJS_DB_GBP_REFRESH_TOKEN`, `CUBEJS_DB_GBP_ACCOUNT_IDS` (optional; empty = all accounts from Account Management API), `CUBEJS_DB_GBP_LOCATION_IDS` (optional filter), `CUBEJS_DB_GBP_DAYS` (540), re-fetch 7 days. Base URLs overridable by one `CUBEJS_DB_GBP_API_URL` (fake serves all hosts' paths).

- [ ] Tests first: accounts → locations discovery with `nextPageToken` over 3 pages; `locations:fetchMultiDailyMetricsTimeSeries` → `location_daily` (one column per DailyMetric); `searchkeywords/impressions/monthly` → `search_keywords_monthly`; v4 reviews with paging → `reviews`; one failing location keeps the others; 403 reaches `test_connection`; gate tests.
- [ ] Implement; form entry "Google Business Profile" (instructions: the Google Cloud project must be approved for the Business Profile APIs; OAuth refresh token of a user who manages the locations). Commit `feat(drivers): Google Business Profile connector`.

### Task 2: `threads`

**Files:** `api/threads.rs`, `api/threads_tests.rs`. Base `CUBEJS_DB_THREADS_API_URL` default `https://graph.threads.net`, version `CUBEJS_DB_THREADS_API_VERSION` default `v1.0`.

**Config:** `CUBEJS_DB_THREADS_ACCESS_TOKEN` (long-lived), `CUBEJS_DB_THREADS_DAYS` (90), re-fetch 7 days. Refresh the token via `refresh_access_token?grant_type=th_refresh_token` when it is older than 30 days (or on 190/expired), persisting the new one in `.secrets`.

- [ ] Tests first: `/me` profile; `threads_insights` → `user_daily`; `/me/threads` paged via `paging.cursors.after` over 3 pages → `posts` with per-post insights; invalid metric dropped with one warning; token refresh persisted and read back after restart; gate tests.
- [ ] Implement; form entry "Threads". Commit `feat(drivers): Threads connector`.

### Task 3: `whatsapp`

**Files:** `api/meta/whatsapp.rs` (reuse `api/meta` Graph client, version default v26.0), tests alongside.

**Config:** `CUBEJS_DB_WHATSAPP_ACCESS_TOKEN` (system user, `whatsapp_business_management`), `CUBEJS_DB_WHATSAPP_WABA_IDS` (comma, required), `CUBEJS_DB_WHATSAPP_DAYS` (90), re-fetch 7 days.

- [ ] Tests first: `phone_numbers` and `message_templates` paging; `analytics` field (DAY granularity) → `message_daily`; `pricing_analytics` → `pricing_daily`; `template_analytics` (template id batches as the API limits) → `template_daily`; one failing WABA keeps the others; Meta rate-limit code retried; gate tests.
- [ ] Implement; form entry "WhatsApp Business". Commit `feat(drivers): WhatsApp Business connector`.

### Task 4: `pinterest`

**Files:** `api/pinterest.rs`, `api/pinterest_tests.rs`. Base `CUBEJS_DB_PINTEREST_API_URL` default `https://api.pinterest.com`, `/v5/…`.

**Config:** `CUBEJS_DB_PINTEREST_CLIENT_ID`, `CUBEJS_DB_PINTEREST_CLIENT_SECRET`, `CUBEJS_DB_PINTEREST_REFRESH_TOKEN` (or `CUBEJS_DB_PINTEREST_ACCESS_TOKEN` alone), `CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS` (optional; empty = `/v5/ad_accounts`), `CUBEJS_DB_PINTEREST_DAYS` (90), re-fetch 7 days; date chunks within the API's per-request limit.

- [ ] Tests first: `user_account/analytics` → `user_daily`; `pins` bookmark paging over 3 pages; `ad_accounts`, `campaigns`, `campaigns/analytics` → `campaign_daily` with micro → unit; refresh token rotation persisted; 401 reaches `test_connection`; gate tests.
- [ ] Implement; form entry "Pinterest". Commit `feat(drivers): Pinterest connector`.

### Task 5: `microsoftads`

**Files:** `api/microsoftads.rs`, `api/microsoftads_tests.rs`. Reporting v13 (REST JSON endpoints if current, otherwise SOAP), Campaign Management for the snapshot. OAuth token URL `https://login.microsoftonline.com/common/oauth2/v2.0/token`, scope `https://ads.microsoft.com/msads.manage offline_access`; all URLs overridable.

**Config:** `CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN`, `CUBEJS_DB_MICROSOFTADS_CLIENT_ID`, `CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET` (optional for public clients), `CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN`, `CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID`, `CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS` (comma), `CUBEJS_DB_MICROSOFTADS_DAYS` (90), re-fetch 14 days.

- [ ] Tests first: submit → poll (Pending ×2 then Success) → download zip with CSV → `campaign_daily`/`keyword_daily`; poll limit exceeded keeps old rows; CSV with report header/footer rows parsed; one failing account keeps the others; refresh token rotation persisted; auth error reaches `test_connection`; gate tests.
- [ ] Implement; form entry "Microsoft Advertising". Commit `feat(drivers): Microsoft Advertising connector`.
