# Listagem por subpasta Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The catalog build lists a folder one level at a time, in parallel, streams files into the header reads, and publishes the Parquet while it builds.

**Architecture:** A prefix-queue walk over `ListObjectsV2` with `delimiter=/` (up to 8 pages in flight) feeds a channel; `build_folder` consumes it concurrently, reading headers as files arrive, checkpointing the index and republishing the Parquet (rows so far + unseen previous rows) on a timer.

**Tech Stack:** Rust, tokio, futures, aws-sdk-s3, DuckDB (COPY to Parquet).

**Spec:** `docs/superpowers/specs/2026-11-29-minio-listagem-por-subpasta-design.md`

## Global Constraints

- Cargo: `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo test -j 4 -p cubedriver minio` (always `-j 4`); never `cargo fmt` on the workspace (format only touched files with `rustfmt --edition 2021 <file>`).
- Never write to the user's bucket; tests use the in-process `MockServer` only.
- Keep: ETag reuse rules, `max_files()` cap and its warning, `CHECKPOINT_ROWS` index checkpoints, `header_error` per file, a failed listing leaves the previous Parquet and index untouched (an index checkpoint of reads already made is fine).
- Constants: `LIST_CONCURRENCY: usize = 8` (in `mod.rs`), `PUBLISH_INTERVAL: Duration = 30 s` (in `catalog/build.rs`), listing progress log at most every 30 s.
- The final Parquet is in key order and holds exactly the files listed this build.

## Review Focus

- A folder with files at several depths (`a.sgy`, `x/b.sgy`, `x/y/c.sgy`) and a subfolder with more keys than one page: every file listed once, none twice.
- The cap reached mid-walk: listing stops (no further pages requested after the cap is hit), `truncated` is true, exactly `max` files.
- A page that fails: the build fails, previous Parquet unchanged.
- A rebuild where some files were deleted: a mid-build publish may still show them; the final Parquet does not.
- Hidden keys (`_staging/…`, `.x`) and `…/` directory markers never become rows.

---

### Task 1: Level-by-level walk and streaming build

**Files:**
- Modify: `rust/cube/cubedriver/src/minio/mod.rs` (replace `list_all` with the walk)
- Modify: `rust/cube/cubedriver/src/minio/catalog/build.rs` (`build_folder` consumes the stream, publishes mid-build)
- Test: `rust/cube/cubedriver/src/minio/catalog/build_tests.rs` (mock lists honour `delimiter`)

**Interfaces:**
- Produces in `mod.rs`: `pub(crate) async fn walk(&self, bucket: &str, prefix: &str, max: usize, tx: futures::channel::mpsc::Sender<ObjectInfo>) -> Result<bool>` — sends every object under `prefix` (any depth), listing with `delimiter("/")`; returns whether it stopped at `max`. Up to `LIST_CONCURRENCY` pages in flight (a `FuturesUnordered` over a `VecDeque` of `(prefix, Option<token>)`); a truncated page re-queues its prefix with the next token; common prefixes are queued. Stops sending and requesting once `max` were sent. Logs `MinIO catalog: listing s3://{bucket}/{prefix}: {folders} folders, {files} files so far` at most every 30 s. A closed receiver ends the walk quietly.
- `build_folder` keeps its signature and return value.

- [ ] **Step 1: Mock delimiter support.** In `build_tests.rs` `answer`, when the query has `delimiter=%2F`, return only keys directly under the prefix as `<Contents>` and the next-level folders as `<CommonPrefixes><Prefix>…</Prefix></CommonPrefixes>`, paging both together 2 entries per page with the same continuation scheme. Record each list request's prefix so tests can assert on them.

- [ ] **Step 2: Failing tests** (in `build_tests.rs`):
  - `walk_lists_every_depth_once`: objects `das/a.sgy`, `das/x/b.sgy`, `das/x/c.sgy`, `das/x/d.sgy`, `das/x/y/e.sgy`, `das/z/f.dat`; `build_folder(.., "das", ..)` gives 6 rows with paths `a.sgy, x/b.sgy, x/c.sgy, x/d.sgy, x/y/e.sgy, z/f.dat` in that order; every list request carries `delimiter=%2F`; the prefixes requested include `das/`, `das/x/`, `das/x/y/`, `das/z/`.
  - `walk_stops_at_the_cap`: 7 files across 3 subfolders, `max = 3`: 3 rows, and the log/flag path warns (assert rows == 3).
  - `failed_page_keeps_previous_catalog`: build once, then make list requests for `das/x/` answer 500; second build (after changing an ETag so it is not "unchanged") returns Err and the Parquet bytes are unchanged.
  - `publish_due_rule`: expose `pub(crate) fn publish_due(read: usize, since_last: Duration, published_once: bool) -> bool` (due when `read > 0 && (!published_once || since_last >= PUBLISH_INTERVAL)`) and unit-test it: `(0, 0s, false) -> false`, `(1, 0s, false) -> true`, `(10, 10s, true) -> false`, `(10, 31s, true) -> true`.
  - Existing build tests keep passing unchanged except where they assert on non-delimiter list requests.

- [ ] **Step 3: Implement `walk`** in `mod.rs` and remove `list_all` (update callers).

- [ ] **Step 4: Streaming `build_folder`.** Run `driver.walk(..)` and the consumer together (`futures::join!` or `try_join!`, no `tokio::spawn` needed). The consumer filters directory markers and hidden keys, reuses previous index entries as today, and pushes the rest into `buffer_unordered(HEADER_CONCURRENCY)` reads as they arrive. Index checkpoint every `CHECKPOINT_ROWS` reads as today. After each read, when `publish_due(read, since last publish, published yet)` is true, write the Parquet from (entries so far + previous entries not yet seen), sorted by key, through the same temp-file-and-rename path. A walk error fails the build after the reads in flight end; do not publish after a walk error. The "unchanged" shortcut (nothing read, nothing gone, Parquet current) still just touches the file. Truncation warning as today.

- [ ] **Step 5: Run** `env -i HOME=$HOME PATH=$PATH CARGO_INCREMENTAL=0 cargo test -j 4 -p cubedriver minio` — all pass; `cargo clippy -j 4 -p cubedriver --tests` no new warnings in touched files.

- [ ] **Step 6: Commit** `feat(minio): catalog lists folders level by level and publishes while building`.
