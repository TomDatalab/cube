# Conectores de drives Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `gdrive`, `onedrive` and `dropbox` connectors that list a drive's files, let the user pick files in the playground, and expose only the picked files as tables.

**Architecture:** A generic `cubedriver/src/drive/` engine: `DriveSource` trait (list a folder, get file metadata, download/export) + `DriveDriver<S>` that downloads only the files in `CUBEJS_DB_<TYPE>_FILES`, converts spreadsheets to Parquet, and serves one view per file/sheet through the confined read-only DuckDB of `api/` (reusing `api::{gate, readonly, secrets, http, auth}`). A server endpoint lists a folder for the playground; a file-browser dialog on the data source page saves the selection through the existing data-source settings path.

**Tech Stack:** Rust, tokio, reqwest, DuckDB/Parquet, `calamine` (pure Rust) for spreadsheets, React playground.

**Spec:** `docs/superpowers/specs/2026-12-02-conectores-drives-design.md` (user ruling: list and let the user choose; NOT MinIO's whole-folder behaviour)

## Global Constraints

- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo … -j 4` from `rust/cube`; never `cargo fmt` the workspace; delete nothing outside `rust/cube/target/debug/incremental`. Each task ends with `-p cubedriver --lib -- <type>`, `-- drive`, `-- api`, `-- factory`, the touched cubeserver tests, `cargo check -p cubeplanner -p cubeconfig -p cubeserver`, `cargo test -p cubeconfig --lib`, and the playground vitest files it touched.
- Tests never call real services: in-process fake servers; base URLs overridable by `CUBEJS_DB_<TYPE>_API_URL` (and `_CONTENT_URL` / `_AUTH_URL` where the service uses other hosts). Confirm current endpoints from official docs first and cite them in the report.
- Secrets never in logs/errors/Debug/URLs or in the listing endpoint's answers; fingerprint = SHA-256 of configured key material.
- Health check never calls the service; `test_connection` does (lists the root), within 30 s.
- Nothing becomes a table unless picked. Selection = `CUBEJS_DB_<TYPE>_FILES`, a JSON array of `{"id": "...", "name": "..."}`; invalid JSON is a config error naming the variable.
- Downloads are atomic (temp + rename); a failed refresh keeps the previous copy and views; file names from the service never become paths (store by hashed id).
- `CUBEJS_DB_<TYPE>_MAX_FILE_MB` (1024): the listing marks larger files not selectable; the driver skips them with one warning.
- Refresh TTL default 15 min, `CUBEJS_DB_<TYPE>_REFRESH_MINUTES`; a refresh reads metadata of the picked files only and re-downloads those whose version/etag/hash changed.
- Entity = each picked file (verify = its metadata read with the configured credential); `api/gate.rs` rules apply (hidden until verified, 24 h re-check, 7-day grace, hide on refusal; rate limit never a refusal). A picked file deleted upstream keeps its last copy with a warning.
- DuckDB confined and read-only (`api/readonly.rs`); allowed paths = the visible files.
- Rotating refresh tokens persist via `api::secrets`, re-read before every renewal and after a failed one; a credential seen for the first time is renewed at once; schedule from `expires_in`.
- Listing endpoint: authenticated like the other playground/data-source endpoints and restricted to users who may edit that data source (same RBAC check as saving its settings); never lists for a data source of another organization.
- No new C libraries.
- Register each db type in cubedriver `KNOWN_DB_TYPES`/`IMPLEMENTED_DB_TYPES`/`create_with_env`/`NEEDS_ENV`, cubeconfig `KNOWN_DB_TYPES`, cubeplanner `DB_TYPE_DIALECTS` (DuckDb; declared size = entry count); Cargo feature per connector in defaults depending on an internal `drive` feature (which depends on `api`). Form entries in `packages/cubejs-playground/src/shared/env-vars-db-map.tsx` with SVG logos; secret names match `isSecretSetting`. The playground runs over plain HTTP on a LAN IP: no `crypto.randomUUID`, clipboard or other secure-context-only APIs.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

- A file removed from the selection disappears from the tables and its copy is deleted; re-adding it downloads again.
- Two picked files whose sanitised names collide (`Vendas.csv`, `vendas.CSV`, or same name in two folders) get distinct, stable table names.
- A picked spreadsheet gains or loses a sheet: tables follow on the next refresh.
- Listing pagination over ≥3 pages returns every entry once; folders first, then files, sorted by name.
- A user without edit rights on the data source cannot list its files (403).

---

### Task 1: Drive engine, listing endpoint, file picker, and `gdrive`

**Files:** `cubedriver/src/drive/mod.rs` (trait, driver, refresh), `drive/sheets.rs` (xlsx/xlsm/xls/ods → one Parquet per sheet with `calamine`; header row; per-column type inference; empty/duplicate headers renamed `column_N` / `name_2`), `drive/tables.rs` (selection parsing, table naming, views), `drive/tests.rs`; `drive/gdrive.rs`, `drive/gdrive_tests.rs`; the cubeserver route and its test; playground `FilePickerDialog` (+ vitest) wired into the data source page for these three types.

**Interfaces (Produces):** `trait DriveSource { fn schema(&self) -> &'static str; async fn list(&self, folder: Option<&str>, page: Option<&str>) -> Result<Listing /* entries, next_page */>; async fn metadata(&self, id: &str) -> Result<Entry>; async fn download(&self, entry: &Entry, dest: &Path) -> Result<()>; fn credential_fingerprint(&self) -> String; fn denies_access(&self, msg: &str) -> bool; }` with `Entry { id, name, path_hint, is_folder, mime, size, modified, version, readable: bool }`; `DriveDriver<S>` implements `Driver`; a `Driver`-level hook the server can call to list (e.g. `fn as_file_lister(&self) -> Option<&dyn FileLister>`), so the endpoint needs no per-type code. Endpoint: `GET /playground/data-sources/{name}/files?folder=<id>&page=<token>` (match the existing playground route naming) → `{ entries: [...], nextPage }`.

**gdrive config:** auth either `CUBEJS_DB_GDRIVE_CREDENTIALS` (service-account JSON or base64) or `CUBEJS_DB_GDRIVE_CLIENT_ID`/`_CLIENT_SECRET`/`_REFRESH_TOKEN`; scope `https://www.googleapis.com/auth/drive.readonly`; optional `CUBEJS_DB_GDRIVE_FOLDER_ID` as browse root; top level lists My Drive, Shared with me and shared drives; `supportsAllDrives=true&includeItemsFromAllDrives=true`; Google Sheets downloaded via `files/{id}/export` as xlsx.

- [ ] Engine tests first (fake source): only picked files become tables; CSV, Parquet, JSON, xlsx with 2 sheets; unpick removes table and copy; changed version re-downloads, unchanged does not; name collisions; sheet added/removed; atomicity; size cap; gate scenario.
- [ ] gdrive tests: `files.list` with `q='<id>' in parents and trashed=false` paging over 3 pages; Sheets export; metadata `version`/`md5Checksum`; 403/404 reaches `test_connection` and the listing; service account and OAuth paths.
- [ ] Endpoint test: lists, paginates, hides secrets, 403 without edit rights.
- [ ] Picker: folder navigation with breadcrumb, filter by name in the current folder, checkboxes only on readable files under the size cap, selected list with remove, save writes `CUBEJS_DB_GDRIVE_FILES`; vitest for selection state and the saved value.
- [ ] Implement; form entry "Google Drive". Commit `feat(drivers): drive file picker engine and Google Drive connector`.

### Task 2: `onedrive`

**Files:** `drive/onedrive.rs`, `drive/onedrive_tests.rs`. Graph base `CUBEJS_DB_ONEDRIVE_API_URL` default `https://graph.microsoft.com/v1.0`; token URL `https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token`.

**Config:** `CUBEJS_DB_ONEDRIVE_TENANT_ID` (default `common`), `CUBEJS_DB_ONEDRIVE_CLIENT_ID`, `CUBEJS_DB_ONEDRIVE_CLIENT_SECRET`, `CUBEJS_DB_ONEDRIVE_REFRESH_TOKEN` (delegated, rotating; scope `Files.Read.All offline_access`) or none (client credentials, `https://graph.microsoft.com/.default`, then `CUBEJS_DB_ONEDRIVE_DRIVE_ID` required); `CUBEJS_DB_ONEDRIVE_DRIVE_ID` (default the user's drive); optional browse root `CUBEJS_DB_ONEDRIVE_FOLDER_ID`; `CUBEJS_DB_ONEDRIVE_FILES`.

- [ ] Tests first: children paging via `@odata.nextLink` over 3 pages; metadata `eTag`/`cTag`; download via `@microsoft.graph.downloadUrl` (no auth header to the pre-authenticated URL); 429 with `Retry-After`; token rotation persisted and two-instance safety; gate tests; listing through the endpoint.
- [ ] Implement; form entry "OneDrive / SharePoint". Commit `feat(drivers): OneDrive connector`.

### Task 3: `dropbox`

**Files:** `drive/dropbox.rs`, `drive/dropbox_tests.rs`. API `CUBEJS_DB_DROPBOX_API_URL` default `https://api.dropboxapi.com`, content `CUBEJS_DB_DROPBOX_CONTENT_URL` default `https://content.dropboxapi.com`, token `https://api.dropboxapi.com/oauth2/token`.

**Config:** `CUBEJS_DB_DROPBOX_APP_KEY`, `CUBEJS_DB_DROPBOX_APP_SECRET`, `CUBEJS_DB_DROPBOX_REFRESH_TOKEN`, optional browse root `CUBEJS_DB_DROPBOX_FOLDER_PATH`, `CUBEJS_DB_DROPBOX_ROOT_NAMESPACE_ID` (sent as `Dropbox-API-Path-Root`), `CUBEJS_DB_DROPBOX_FILES` (ids `id:…`).

- [ ] Tests first: `files/list_folder` + `list_folder/continue` with `has_more` over 3 pages; `files/get_metadata` by id with `content_hash`; `files/download` with `Dropbox-API-Arg` (non-ASCII escaped as the API requires); 429 `too_many_requests` with `retry_after`; gate tests; listing through the endpoint.
- [ ] Implement; form entry "Dropbox". Commit `feat(drivers): Dropbox connector`.
