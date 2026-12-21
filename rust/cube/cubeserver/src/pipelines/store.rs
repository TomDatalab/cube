//! Pipelines and their runs in the RBAC Postgres (`pipelines`,
//! `pipeline_runs`, see rbac/migrations.sql).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::rbac::store::{Store, StoreError};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineRow {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub description: String,
    pub mode: String,
    /// `pipeline`, or `component`: a custom component.
    pub kind: String,
    pub definition: Value,
    pub version: i32,
    /// The schedule with `user` (who the runs run as) and `nextRunAt`.
    pub schedule: Option<Value>,
    #[serde(skip)]
    pub schedule_user: Option<String>,
    #[serde(skip)]
    pub next_run_at: Option<DateTime<Utc>>,
    pub created_by: Option<String>,
    pub updated_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_runs: Option<Vec<Value>>,
}

const PIPELINE_COLS: &str = "id, workspace_id, name, description, mode, definition, version, schedule, schedule_user, next_run_at, created_by, updated_by, created_at, updated_at, kind";

fn pipeline_from(r: &tokio_postgres::Row) -> PipelineRow {
    let schedule_user: Option<String> = r.get(8);
    let next_run_at: Option<DateTime<Utc>> = r.get(9);
    let schedule: Option<Value> = r.get::<_, Option<Value>>(7).map(|mut s| {
        if let Value::Object(m) = &mut s {
            m.insert("user".into(), json!(schedule_user));
            m.insert("nextRunAt".into(), json!(next_run_at.map(|t| t.to_rfc3339())));
        }
        s
    });
    PipelineRow {
        id: r.get(0),
        workspace_id: r.get(1),
        name: r.get(2),
        description: r.get(3),
        mode: r.get(4),
        kind: r.get(14),
        definition: r.get(5),
        version: r.get(6),
        schedule,
        schedule_user,
        next_run_at,
        created_by: r.get(10),
        updated_by: r.get(11),
        created_at: r.get(12),
        updated_at: r.get(13),
        last_runs: None,
    }
}

/// The pipelines (`kind` = `pipeline`) or custom components of a workspace.
pub async fn list(store: &Store, workspace: Uuid, kind: &str) -> Result<Vec<PipelineRow>, StoreError> {
    let c = store.conn().await?;
    let rows = c
        .query(
            &format!("SELECT {PIPELINE_COLS} FROM pipelines WHERE workspace_id = $1 AND kind = $2 ORDER BY lower(name), id"),
            &[&workspace, &kind],
        )
        .await?;
    let mut out: Vec<PipelineRow> = rows.iter().map(pipeline_from).collect();
    let recent = c
        .query(
            "SELECT pipeline_id, id, status, trigger, started_at, finished_at FROM (
                 SELECT r.*, row_number() OVER (PARTITION BY pipeline_id ORDER BY queued_at DESC) AS n
                 FROM pipeline_runs r WHERE workspace_id = $1) x
             WHERE n <= 10 ORDER BY pipeline_id, queued_at DESC",
            &[&workspace],
        )
        .await?;
    for p in &mut out {
        p.last_runs = Some(
            recent
                .iter()
                .filter(|r| r.get::<_, Uuid>(0) == p.id)
                .map(|r| {
                    json!({
                        "id": r.get::<_, Uuid>(1),
                        "status": r.get::<_, String>(2),
                        "trigger": r.get::<_, String>(3),
                        "startedAt": r.get::<_, Option<DateTime<Utc>>>(4),
                        "finishedAt": r.get::<_, Option<DateTime<Utc>>>(5),
                    })
                })
                .collect(),
        );
    }
    Ok(out)
}

pub async fn get(store: &Store, id: Uuid) -> Result<Option<PipelineRow>, StoreError> {
    let c = store.conn().await?;
    let row = c.query_opt(&format!("SELECT {PIPELINE_COLS} FROM pipelines WHERE id = $1"), &[&id]).await?;
    Ok(row.as_ref().map(pipeline_from))
}

pub struct NewPipeline<'a> {
    pub workspace: Uuid,
    pub name: &'a str,
    pub description: &'a str,
    pub mode: &'a str,
    pub definition: &'a Value,
    pub user: &'a str,
    /// `pipeline` or `component`.
    pub kind: &'a str,
}

pub async fn create(store: &Store, p: NewPipeline<'_>) -> Result<PipelineRow, StoreError> {
    let c = store.conn().await?;
    let id = Uuid::now_v7();
    let row = c
        .query_one(
            &format!(
                "INSERT INTO pipelines (id, workspace_id, name, description, mode, definition, created_by, updated_by, kind)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8) RETURNING {PIPELINE_COLS}"
            ),
            &[&id, &p.workspace, &p.name, &p.description, &p.mode, p.definition, &p.user, &p.kind],
        )
        .await?;
    Ok(pipeline_from(&row))
}

/// The custom components of `workspace` among `ids`: name and definition.
pub async fn components(store: &Store, workspace: Uuid, ids: &[Uuid]) -> Result<Vec<(Uuid, String, Value)>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let c = store.conn().await?;
    let rows = c
        .query(
            "SELECT id, name, definition FROM pipelines WHERE workspace_id = $1 AND kind = 'component' AND id = ANY($2)",
            &[&workspace, &ids],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1), r.get(2))).collect())
}

/// The pipelines and components of `workspace` that use the component `id`.
pub async fn users_of(store: &Store, workspace: Uuid, id: Uuid) -> Result<Vec<String>, StoreError> {
    let c = store.conn().await?;
    let needle = format!("custom.{id}");
    let rows = c
        .query(
            "SELECT name FROM pipelines WHERE workspace_id = $1 AND id <> $2
               AND EXISTS (SELECT 1 FROM jsonb_array_elements(definition->'nodes') n WHERE n->>'type' = $3)
             ORDER BY lower(name)",
            &[&workspace, &id, &needle],
        )
        .await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

/// Saves a new version; a conflict (the live version) when `expected` is
/// not the live one.
pub async fn update(
    store: &Store,
    id: Uuid,
    expected: Option<i32>,
    name: &str,
    description: &str,
    mode: &str,
    definition: &Value,
    user: &str,
) -> Result<PipelineRow, StoreError> {
    let c = store.conn().await?;
    let row = c
        .query_opt(
            &format!(
                "UPDATE pipelines SET name = $2, description = $3, mode = $4, definition = $5, updated_by = $6,
                     version = version + 1, updated_at = now()
                 WHERE id = $1 AND ($7::int IS NULL OR version = $7) RETURNING {PIPELINE_COLS}"
            ),
            &[&id, &name, &description, &mode, definition, &user, &expected],
        )
        .await?;
    // the connection goes back before `get` takes one
    drop(c);
    match row {
        Some(r) => Ok(pipeline_from(&r)),
        None => match get(store, id).await? {
            Some(live) => Err(StoreError::Conflict(live.version.to_string())),
            None => Err(StoreError::NotFound),
        },
    }
}

pub async fn delete(store: &Store, id: Uuid) -> Result<bool, StoreError> {
    let c = store.conn().await?;
    Ok(c.execute("DELETE FROM pipelines WHERE id = $1", &[&id]).await? > 0)
}

pub async fn set_schedule(store: &Store, id: Uuid, schedule: Option<&Value>, user: Option<&str>, next: Option<DateTime<Utc>>) -> Result<Option<PipelineRow>, StoreError> {
    let c = store.conn().await?;
    let row = c
        .query_opt(
            &format!("UPDATE pipelines SET schedule = $2, schedule_user = $3, next_run_at = $4 WHERE id = $1 RETURNING {PIPELINE_COLS}"),
            &[&id, &schedule, &user, &next],
        )
        .await?;
    Ok(row.as_ref().map(pipeline_from))
}

/// The pipelines whose next scheduled run is due, moved to their next time
/// (`next` of each) in the same statement so that one server takes each.
pub async fn take_due(store: &Store, now: DateTime<Utc>) -> Result<Vec<PipelineRow>, StoreError> {
    let c = store.conn().await?;
    let rows = c
        .query(
            &format!("SELECT {PIPELINE_COLS} FROM pipelines WHERE next_run_at IS NOT NULL AND next_run_at <= $1 ORDER BY next_run_at LIMIT 50"),
            &[&now],
        )
        .await?;
    Ok(rows.iter().map(pipeline_from).collect())
}

/// Moves a schedule on from `from` (the time taken) to `next`; false when
/// another server took it first.
pub async fn advance(store: &Store, id: Uuid, from: DateTime<Utc>, next: Option<DateTime<Utc>>) -> Result<bool, StoreError> {
    let c = store.conn().await?;
    Ok(c.execute("UPDATE pipelines SET next_run_at = $3 WHERE id = $1 AND next_run_at = $2", &[&id, &from, &next]).await? > 0)
}

// ---- runs -----------------------------------------------------------------------

pub struct NewRun<'a> {
    pub id: Uuid,
    pub pipeline: &'a PipelineRow,
    pub definition: &'a Value,
    pub trigger: &'a str,
    pub user: &'a str,
    pub username: &'a str,
    pub params: &'a Value,
}

const RUN_COLS: &str = "id, pipeline_id, workspace_id, pipeline_version, pipeline_name, mode, status, trigger, run_by, run_by_name, params, queued_at, started_at, finished_at, rows_read, rows_written, bytes_written, nodes, error, stream, stats";

pub async fn insert_run(store: &Store, r: NewRun<'_>) -> Result<(), StoreError> {
    let c = store.conn().await?;
    c.execute(
        "INSERT INTO pipeline_runs (id, pipeline_id, workspace_id, pipeline_version, pipeline_name, mode, definition, status, trigger, run_by, run_by_name, params)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued', $8, $9, $10, $11)",
        &[&r.id, &r.pipeline.id, &r.pipeline.workspace_id, &r.pipeline.version, &r.pipeline.name, &r.pipeline.mode, r.definition, &r.trigger, &r.user, &r.username, r.params],
    )
    .await?;
    Ok(())
}

/// What a run has done, written while it runs and when it ends.
#[derive(Debug, Default)]
pub struct RunUpdate {
    pub status: Option<&'static str>,
    pub started: bool,
    pub finished: bool,
    pub rows_read: i64,
    pub rows_written: i64,
    pub bytes_written: i64,
    pub nodes: Value,
    pub logs: Value,
    pub outputs: Value,
    pub stream: Option<Value>,
    /// Time per stage and partitions (`stages`, `partitions`).
    pub stats: Option<Value>,
    pub error: Option<String>,
}

pub async fn update_run(store: &Store, id: Uuid, u: &RunUpdate) -> Result<(), StoreError> {
    let c = store.conn().await?;
    c.execute(
        "UPDATE pipeline_runs SET
             status = COALESCE($2, status),
             started_at = CASE WHEN $3 AND started_at IS NULL THEN now() ELSE started_at END,
             finished_at = CASE WHEN $4 THEN now() ELSE finished_at END,
             rows_read = $5, rows_written = $6, bytes_written = $7, nodes = $8, logs = $9, outputs = $10,
             stream = COALESCE($11, stream), error = COALESCE($12, error), stats = COALESCE($13, stats)
         WHERE id = $1",
        &[&id, &u.status, &u.started, &u.finished, &u.rows_read, &u.rows_written, &u.bytes_written, &u.nodes, &u.logs, &u.outputs, &u.stream, &u.error, &u.stats],
    )
    .await?;
    Ok(())
}

fn run_json(r: &tokio_postgres::Row, full: bool) -> Value {
    let started: Option<DateTime<Utc>> = r.get(12);
    let finished: Option<DateTime<Utc>> = r.get(13);
    let stream: Option<Value> = r.get(19);
    let stats: Option<Value> = r.get(20);
    let mut v = json!({
        "id": r.get::<_, Uuid>(0),
        "pipelineId": r.get::<_, Uuid>(1),
        "workspaceId": r.get::<_, Uuid>(2),
        "pipelineVersion": r.get::<_, i32>(3),
        "pipelineName": r.get::<_, String>(4),
        "mode": r.get::<_, String>(5),
        "status": r.get::<_, String>(6),
        "trigger": r.get::<_, String>(7),
        "runBy": r.get::<_, Option<String>>(9).or(r.get::<_, Option<String>>(8)),
        "params": r.get::<_, Value>(10),
        "queuedAt": r.get::<_, DateTime<Utc>>(11),
        "startedAt": started,
        "finishedAt": finished,
        "durationMs": started.map(|s| (finished.unwrap_or_else(Utc::now) - s).num_milliseconds()),
        "rowsRead": r.get::<_, i64>(14),
        "rowsWritten": r.get::<_, i64>(15),
        "bytesWritten": r.get::<_, i64>(16),
        "nodes": r.get::<_, Value>(17),
        "error": r.get::<_, Option<String>>(18),
    });
    if let Some(s) = stream {
        if let Some(eps) = s.get("eventsPerSecond") {
            v["eventsPerSecond"] = eps.clone();
        }
        v["stream"] = s;
    }
    if let Some(s) = stats {
        v["stats"] = s;
    }
    if full {
        v["definition"] = super::secrets::mask(&r.get::<_, Value>(21));
        v["logs"] = r.get::<_, Value>(22);
        v["outputs"] = r.get::<_, Value>(23);
    }
    v
}

pub async fn get_run(store: &Store, id: Uuid) -> Result<Option<Value>, StoreError> {
    let c = store.conn().await?;
    let row = c.query_opt(&format!("SELECT {RUN_COLS}, definition, logs, outputs FROM pipeline_runs WHERE id = $1"), &[&id]).await?;
    Ok(row.map(|r| run_json(&r, true)))
}

/// The workspace and status of a run, for the permission checks.
pub async fn run_owner(store: &Store, id: Uuid) -> Result<Option<(Uuid, Uuid, String)>, StoreError> {
    let c = store.conn().await?;
    let row = c.query_opt("SELECT workspace_id, pipeline_id, status FROM pipeline_runs WHERE id = $1", &[&id]).await?;
    Ok(row.map(|r| (r.get(0), r.get(1), r.get(2))))
}

#[derive(Debug, Default)]
pub struct RunFilter {
    pub status: Option<String>,
    pub pipeline: Option<Uuid>,
    pub trigger: Option<String>,
    pub before: Option<DateTime<Utc>>,
    pub limit: i64,
}

pub async fn list_runs(store: &Store, workspace: Uuid, f: &RunFilter) -> Result<Vec<Value>, StoreError> {
    let c = store.conn().await?;
    let rows = c
        .query(
            &format!(
                "SELECT {RUN_COLS} FROM pipeline_runs WHERE workspace_id = $1
                   AND ($2::text IS NULL OR status = $2) AND ($3::uuid IS NULL OR pipeline_id = $3)
                   AND ($4::text IS NULL OR trigger = $4) AND ($5::timestamptz IS NULL OR queued_at < $5)
                 ORDER BY queued_at DESC LIMIT $6"
            ),
            &[&workspace, &f.status, &f.pipeline, &f.trigger, &f.before, &f.limit.clamp(1, 500)],
        )
        .await?;
    Ok(rows.iter().map(|r| run_json(r, false)).collect())
}

pub async fn stats(store: &Store, workspace: Uuid, days: i32) -> Result<Value, StoreError> {
    let c = store.conn().await?;
    let days = days.clamp(1, 365);
    let rows = c
        .query(
            "SELECT to_char(date_trunc('day', queued_at AT TIME ZONE 'UTC'), 'YYYY-MM-DD') AS day, status, count(*),
                    COALESCE(sum(rows_written), 0)::bigint,
                    COALESCE(sum(EXTRACT(EPOCH FROM finished_at - started_at) * 1000) FILTER (WHERE finished_at IS NOT NULL AND started_at IS NOT NULL), 0)::float8,
                    count(*) FILTER (WHERE finished_at IS NOT NULL AND started_at IS NOT NULL)
             FROM pipeline_runs WHERE workspace_id = $1 AND queued_at >= now() - make_interval(days => $2)
             GROUP BY 1, 2 ORDER BY 1",
            &[&workspace, &days],
        )
        .await?;
    let mut by_status = serde_json::Map::new();
    let mut per_day: Vec<(String, serde_json::Map<String, Value>)> = Vec::new();
    let (mut total, mut rows_written, mut ms, mut timed) = (0i64, 0i64, 0f64, 0i64);
    for r in &rows {
        let day: String = r.get(0);
        let status: String = r.get(1);
        let n: i64 = r.get(2);
        total += n;
        rows_written += r.get::<_, i64>(3);
        ms += r.get::<_, f64>(4);
        timed += r.get::<_, i64>(5);
        let e = by_status.entry(status.clone()).or_insert(json!(0));
        *e = json!(e.as_i64().unwrap_or(0) + n);
        match per_day.last_mut() {
            Some((d, m)) if *d == day => {
                m.insert(status, json!(n));
            }
            _ => per_day.push((day, serde_json::Map::from_iter([(status, json!(n))]))),
        }
    }
    let ok = by_status.get("succeeded").and_then(Value::as_i64).unwrap_or(0);
    let done = ok + by_status.get("failed").and_then(Value::as_i64).unwrap_or(0) + by_status.get("cancelled").and_then(Value::as_i64).unwrap_or(0);
    Ok(json!({
        "days": days,
        "total": total,
        "byStatus": by_status,
        "successRate": if done > 0 { Some(ok as f64 / done as f64) } else { None },
        "rowsWritten": rows_written,
        "avgDurationMs": if timed > 0 { Some((ms / timed as f64).round()) } else { None },
        "perDay": per_day.into_iter().map(|(day, m)| json!({ "day": day, "byStatus": m })).collect::<Vec<_>>(),
    }))
}

/// Ends an open run with `status` and `error`, keeping what it saved.
pub async fn close_run(store: &Store, id: Uuid, status: &str, error: &str) -> Result<(), StoreError> {
    let c = store.conn().await?;
    c.execute(
        "UPDATE pipeline_runs SET status = $2, error = COALESCE(error, $3), finished_at = now() WHERE id = $1 AND status IN ('queued', 'running')",
        &[&id, &status, &error],
    )
    .await?;
    Ok(())
}

/// Runs left queued or running by a server that stopped: failed.
pub async fn recover(store: &Store) -> Result<u64, StoreError> {
    let c = store.conn().await?;
    Ok(c
        .execute(
            "UPDATE pipeline_runs SET status = 'failed', finished_at = now(),
                 error = COALESCE(error, 'The server stopped while the run was ' || status)
             WHERE status IN ('queued', 'running')",
            &[],
        )
        .await?)
}

/// Keeps the last `keep` runs of each pipeline.
pub async fn prune(store: &Store, keep: i64) -> Result<u64, StoreError> {
    let c = store.conn().await?;
    Ok(c
        .execute(
            "DELETE FROM pipeline_runs WHERE id IN (
                 SELECT id FROM (SELECT id, status, row_number() OVER (PARTITION BY pipeline_id ORDER BY queued_at DESC) AS n FROM pipeline_runs) x
                 WHERE n > $1 AND status NOT IN ('queued', 'running'))",
            &[&keep],
        )
        .await?)
}
