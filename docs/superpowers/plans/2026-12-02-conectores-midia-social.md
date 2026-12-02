# Conectores de mídia social Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A generic API-connector engine and six new connectors: `searchconsole`, `meta`, `metaads`, `googleads`, `linkedin`, `tiktok`.

**Architecture:** Move `cubedriver/src/google/`'s engine to `cubedriver/src/api/` (`ApiSource`, `ApiDriver<S>`, `TableStore`, `auth`), keep `ga4`/`youtube` on it unchanged in behaviour, then add one source per platform in `cubedriver/src/api/<name>.rs`, each with fake-server tests and a playground form entry.

**Tech Stack:** Rust, tokio, reqwest, DuckDB/Parquet, React playground.

**Spec:** `docs/superpowers/specs/2026-12-02-conectores-midia-social-design.md`

## Global Constraints

- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo … -j 4` from `rust/cube`; never `cargo fmt` the workspace. Disk is tight (~57 GB): delete nothing outside `rust/cube/target`.
- Tests never call real platforms; every base URL and API version is overridable by env (`CUBEJS_DB_<TYPE>_API_URL`, `CUBEJS_DB_<TYPE>_API_VERSION` where versions apply).
- Secrets never in logs/errors/Debug; cache identity includes a credential fingerprint (SHA-256 of the token / key material, never the secret itself).
- Health check never calls the platform; `test_connection` does, within 30 s.
- A failed fetch keeps the previous Parquet; a failing account/page/advertiser does not drop the others' rows in the same table (merge per entity id + date).
- At most 4 concurrent calls per connection; 429 / rate-limit errors (Meta codes 4, 17, 32, 613; Google `RESOURCE_EXHAUSTED`; TikTok code 51010) → backoff and retry up to 3 times.
- Each source declares its refresh TTL (`fn refresh_ttl(&self) -> Duration`): ga4 1 h, youtube unchanged (its own gates), all new connectors 6 h.
- Register every new db type in cubedriver `KNOWN_DB_TYPES`/`IMPLEMENTED_DB_TYPES`/`create_with_env`, cubeconfig `KNOWN_DB_TYPES`, cubeplanner `DB_TYPE_DIALECTS` (DuckDb); Cargo feature per connector, all in `cubedriver` defaults, all depending on an internal `api` feature.
- Form entries in `packages/cubejs-playground/src/shared/env-vars-db-map.tsx` with SVG logos in `src/img/db/`; secret env names must match `isSecretSetting` (end in `KEY`/`TOKEN`/`SECRET` or contain `CREDENTIAL`).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

- Pagination for each platform's cursor style stores every row once (a test per connector with ≥3 pages).
- A deprecated/invalid metric (Meta error code 100 "invalid metric") drops only that metric for that fetch, with one warning; other metrics and tables fill.
- Rate-limit answers are retried with backoff and do not fail the whole refresh when a retry succeeds.
- Snapshot tables (campaigns, pages, accounts) are replaced whole; daily tables merge by (entity id, date) within the re-fetch window.
- Money: Google Ads `cost_micros` → `cost` (÷ 1e6, DOUBLE); currency column carried where the API gives it.

---

### Task 1: Generic engine (`api/`) and Search Console

**Files:** move `cubedriver/src/google/{mod.rs,auth.rs}` → `cubedriver/src/api/{mod.rs,auth.rs}`; `ga4.rs`, `youtube.rs`, `tests.rs` move under `api/` too; `cubedriver/src/google/` removed (keep public re-exports `cubedriver::google::*` → `cubedriver::api::*` only if anything outside cubedriver uses the old paths); create `api/searchconsole.rs`; Cargo features `api` (internal), `ga4 = ["api"]`, `youtube = ["api"]`, `searchconsole = ["api"]`.

**Interfaces (Produces):** `pub trait ApiSource` = today's `GoogleSource` + `fn refresh_ttl(&self) -> Duration`; `pub struct ApiDriver<S: ApiSource>` = today's `GoogleDriver` (constructors `new`, `idle`, `refresh_now` kept); `TableStore` unchanged; `api::auth::{RefreshTokenProvider, service_account_token(…)}`; `api::http::{get_json, post_json}` helpers with the 4-concurrency semaphore and the retry/backoff policy (`fn is_rate_limited(status, body) -> bool` per source via a closure or trait method); `cache_root(env)` reads `CUBEJS_API_CACHE_DIR`, then `CUBEJS_GOOGLE_CACHE_DIR`, default `<cwd>/api-cache`.

- [ ] Step 1: Move and rename; all existing ga4/youtube/factory/bigquery tests pass unchanged except for renamed paths. Commit `refactor(drivers): generic API connector engine`.
- [ ] Step 2: Tests first for `searchconsole` (fake `POST {api}/webmasters/v3/sites/{site}/searchAnalytics/query`, `rowLimit` 25000 with `startRow` paging): five tables per spec; paging over 3 pages; incremental window from newest date − 3; 403 reaches `test_connection`; config needs `CUBEJS_DB_SEARCHCONSOLE_SITE_URL` and `CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS` (service-account JSON or base64), `CUBEJS_DB_SEARCHCONSOLE_DAYS` (90, max 480).
- [ ] Step 3: Implement; form entry "Google Search Console" (instructions: add the service account e-mail as a user of the property in Search Console). Tests green; commit `feat(drivers): Google Search Console connector`.

### Task 2: `meta` and `metaads` (Graph API)

**Files:** `api/meta/mod.rs` (shared Graph client: base URL `CUBEJS_DB_META_API_URL` default `https://graph.facebook.com`, version `CUBEJS_DB_META_API_VERSION` default `v21.0`, `access_token` sent as `Authorization: Bearer`, `paging.next` follow, error parsing with codes), `api/meta/pages.rs` (db type `meta`), `api/meta/ads.rs` (db type `metaads`).

**Config:** `meta`: `CUBEJS_DB_META_ACCESS_TOKEN`, `CUBEJS_DB_META_PAGE_IDS` (comma list; empty = every page the token manages via `/me/accounts`, using each page's own page token from that answer), `CUBEJS_DB_META_PAGE_METRICS`, `CUBEJS_DB_META_IG_METRICS`, `CUBEJS_DB_META_IG_MEDIA_METRICS` (defaults chosen by the builder from currently documented metrics), `CUBEJS_DB_META_DAYS` (90). Instagram accounts = each page's `instagram_business_account`. `metaads`: `CUBEJS_DB_METAADS_ACCESS_TOKEN`, `CUBEJS_DB_METAADS_ACCOUNT_IDS` (`act_…`, comma; empty = `/me/adaccounts`), `CUBEJS_DB_METAADS_CONVERSION_ACTIONS` (default `offsite_conversion.fb_pixel_purchase,lead,complete_registration`), `CUBEJS_DB_METAADS_DAYS` (90), re-fetch window 28 days.

- [ ] Tests first: tables per spec for each type; `paging.next` over 3 pages; invalid metric (error code 100) dropped with the others kept; rate-limit code 17 retried then success; page tokens from `/me/accounts` used for page insights; insights_daily merge by (ad_id, date) within 28 days; one failing ad account keeps the others' rows; 190 (invalid token) reaches `test_connection` without the token.
- [ ] Implement; two form entries "Meta (Facebook + Instagram)" and "Meta Ads" (instructions: Business Manager system-user token with `pages_read_engagement`, `pages_show_list`, `instagram_basic`, `instagram_manage_insights`, `read_insights` / `ads_read`). Commit `feat(drivers): Meta pages, Instagram and Meta Ads connectors`.

### Task 3: `googleads`

**Files:** `api/googleads.rs`. Base `CUBEJS_DB_GOOGLEADS_API_URL` default `https://googleads.googleapis.com`, version `CUBEJS_DB_GOOGLEADS_API_VERSION` default `v19`; `POST /{version}/customers/{cid}/googleAds:searchStream` with headers `developer-token`, optional `login-customer-id`; OAuth via `RefreshTokenProvider` (scope `https://www.googleapis.com/auth/adwords`).

**Config:** `CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN`, `CUBEJS_DB_GOOGLEADS_CLIENT_ID`, `CUBEJS_DB_GOOGLEADS_CLIENT_SECRET`, `CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN`, `CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS` (comma, dashes stripped), `CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID` (optional), `CUBEJS_DB_GOOGLEADS_DAYS` (90), re-fetch 14 days.

- [ ] Tests first: GAQL per table (assert `segments.date BETWEEN` and selected fields); searchStream array-of-batches response parsed fully; cost_micros → cost; two customers, one failing → the other's rows stored; `RESOURCE_EXHAUSTED` retried; `PERMISSION_DENIED` message reaches `test_connection`.
- [ ] Implement; form entry "Google Ads". Commit `feat(drivers): Google Ads connector`.

### Task 4: `linkedin`

**Files:** `api/linkedin.rs`. Base `CUBEJS_DB_LINKEDIN_API_URL` default `https://api.linkedin.com`, header `LinkedIn-Version` from `CUBEJS_DB_LINKEDIN_API_VERSION` default `202411`, `X-Restli-Protocol-Version: 2.0.0`; token `CUBEJS_DB_LINKEDIN_ACCESS_TOKEN` or refresh (`CUBEJS_DB_LINKEDIN_CLIENT_ID`/`_CLIENT_SECRET`/`_REFRESH_TOKEN`, token URL `https://www.linkedin.com/oauth/v2/accessToken`); `CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS`, `CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS` (both optional; tables of a missing kind stay empty), `CUBEJS_DB_LINKEDIN_DAYS` (90; organic stats API max ~12 months).

- [ ] Tests first: organizationalEntityShareStatistics and organizationalEntityFollowerStatistics with `timeIntervals` DAY → page_daily/follower_daily; adAnalytics `q=analytics&pivot=CAMPAIGN&timeGranularity=DAILY` → ad_daily; `start`/`count` paging; Rest.li URL encoding of `List(urn:li:…)` and `(timeRange:(start:…,end:…))` asserted; 401 reaches `test_connection`.
- [ ] Implement; form entry "LinkedIn". Commit `feat(drivers): LinkedIn connector`.

### Task 5: `tiktok`

**Files:** `api/tiktok.rs`. Base `CUBEJS_DB_TIKTOK_API_URL` default `https://business-api.tiktok.com`, `/open_api/v1.3/…`, header `Access-Token`. Config: `CUBEJS_DB_TIKTOK_ACCESS_TOKEN`, `CUBEJS_DB_TIKTOK_ADVERTISER_IDS` (comma); optional organic: `CUBEJS_DB_TIKTOK_BUSINESS_ID` + `CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN` (+ optional `_APP_ID`, `_APP_SECRET`, `_REFRESH_TOKEN` for `/tt_user/oauth2/refresh_token/`); `CUBEJS_DB_TIKTOK_DAYS` (90), re-fetch 7 days. Responses are HTTP 200 with `code` ≠ 0 on error: treat `code != 0` as failure, 51010 (rate limit) as retryable.

- [ ] Tests first: `campaign/get/` paging (`page_info.total_page`); `report/integrated/get/` with `report_type=BASIC`, `data_level=AUCTION_AD`, `dimensions=["ad_id","stat_time_day"]`, date chunks of at most 30 days; `code` 40001 (auth) reaches `test_connection`; organic tables empty when not configured; `business/get/` + `business/video/list/` when configured.
- [ ] Implement; form entry "TikTok". Commit `feat(drivers): TikTok connector`.

### Task 6: History survives a credential change (added after Task 4's review)

**Why:** cache identity includes a hash of the token (meta, metaads, linkedin, tiktok, and similarly googleads/youtube/ga4/searchconsole keys), so a routine token rotation (Meta/LinkedIn ~60 days) or adding one page/account starts an empty cache and loses history that can't be re-fetched (LinkedIn organic > 12 months, YouTube `video_stats`, Instagram `follower_count` > 30 days).

**Rule that must still hold:** a credential that cannot read an entity never sees that entity's stored rows (Task 2 C-1 of the previous plan).

- [ ] Cache identity = connector type + a stable, non-secret principal where the platform has one (GA4/Search Console: property/site; YouTube: channel ids; Meta: the token's app-scoped user/system-user id from `/me`; Google Ads: customer ids; LinkedIn: organization/ad-account ids; TikTok: advertiser ids / business id). No token bytes in the identity.
- [ ] Entities are stored per entity (rows carry the entity id): adding an entity keeps the others' history; views only expose rows of the currently configured entities.
- [ ] Credential gate: the engine keeps, outside every DuckDB-allowed path, the SHA-256 of the last credential that was verified for each entity. When the configured credential's hash differs, that entity's rows are hidden (views filter it out) until a live check proves the new credential can read that entity (per platform: the entity's own lightweight read — e.g. GA4 1-day report, Meta `/{page-id}?fields=id` with the page token, LinkedIn `organizationAcls`/`adAccountUsers` or a 1-day stats read, Google Ads `customers/{id}` query, TikTok `advertiser/info`, YouTube `channels?id=`), which then records the new hash. A failed check keeps them hidden and logs why.
- [ ] Migration: existing caches keyed the old way are adopted once (move into the new layout if the credential that created them verifies), never deleted silently.
- [ ] Tests per connector type: rotate token → same history visible after verification; different credential without access → old rows never visible; add an entity → others' history kept; remove an entity → its rows hidden.
- [ ] Commit `feat(api): history survives credential changes; per-entity verification`.
