//! Runs pipelines in the background: a run is queued, waits for a slot
//! (`CUBE_PIPELINES_MAX_CONCURRENT`, 4), runs as the user who started it
//! and writes its progress every second. Runs left open by a stopped server
//! fail at start; schedules are taken every 15 s.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Timelike, Utc};
use serde_json::{json, Value};
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

use super::definition::{Definition, Mode};
use super::engine::{self, Executor, Names, Shared};
use super::io::ServerIo;
use super::store::{self, PipelineRow, RunUpdate};
use super::streaming::{self, Cancel};
use crate::app::AppState;
use crate::error::ApiError;
use crate::services::RequestContext;

/// A run in this process.
#[derive(Clone)]
struct Active {
    progress: Shared,
    cancel: Arc<Cancel>,
    done: Arc<Notify>,
    status: Arc<Mutex<&'static str>>,
    workspace: Uuid,
}

pub struct Manager {
    slots: Arc<Semaphore>,
    active: Mutex<HashMap<Uuid, Active>>,
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(default)
}

pub fn manager() -> &'static Manager {
    static MANAGER: OnceLock<Manager> = OnceLock::new();
    MANAGER.get_or_init(|| Manager {
        slots: Arc::new(Semaphore::new(env_usize("CUBE_PIPELINES_MAX_CONCURRENT", 4))),
        active: Mutex::new(HashMap::new()),
    })
}

fn work_dir(run: Uuid) -> PathBuf {
    let base = std::env::var("CUBE_PIPELINES_WORKDIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("cube-pipelines"));
    base.join(run.to_string())
}

fn store_failed(e: crate::rbac::store::StoreError) -> ApiError {
    crate::rbac::handlers::store_error(e, "Conflict")
}

/// The progress of a run as the columns it is saved in.
fn snapshot(progress: &Shared) -> RunUpdate {
    let p = progress.lock().unwrap_or_else(|e| e.into_inner());
    let stream = (p.windows > 0 || p.events > 0).then(|| {
        json!({
            "events": p.events,
            "windows": p.windows,
            "lastWindowEvents": p.last_window_events,
            "lastWindowAt": p.last_window_at,
            "eventsPerSecond": (p.events_per_second * 10.0).round() / 10.0,
        })
    });
    RunUpdate {
        rows_read: p.rows_read as i64,
        rows_written: p.rows_written as i64,
        bytes_written: p.bytes_written as i64,
        nodes: serde_json::to_value(&p.nodes).unwrap_or_default(),
        logs: serde_json::to_value(&p.logs).unwrap_or_default(),
        outputs: serde_json::to_value(&p.outputs).unwrap_or_default(),
        stream,
        stats: Some(json!({ "stages": p.stages, "partitions": p.partitions })),
        ..RunUpdate::default()
    }
}

/// The parameters of a run: the definition's defaults, then `given`.
pub fn parameters(def: &Definition, given: &BTreeMap<String, Value>) -> Result<BTreeMap<String, String>, ApiError> {
    let mut out: BTreeMap<String, String> = def.parameters.iter().map(|p| (p.name.clone(), p.default.clone())).collect();
    for (k, v) in given {
        if !def.parameters.iter().any(|p| &p.name == k) {
            return Err(ApiError::bad_request(format!("The pipeline has no parameter {k}")));
        }
        let text = match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        out.insert(k.clone(), text);
    }
    Ok(out)
}

/// `def` with its custom components expanded (400 when one cannot be).
pub async fn expanded(store: &crate::rbac::store::Store, workspace: Uuid, def: &Definition) -> Result<super::custom::Expanded, ApiError> {
    let library = super::custom::library(store, workspace, def).await.map_err(ApiError::bad_request)?;
    super::custom::expand(def, &library).map_err(|message| {
        ApiError::bad_request(format!("The pipeline cannot run: {message}")).with_problems(json!([{ "message": message, "level": "error" }]))
    })
}

/// The definition of a saved pipeline, with `params` and its custom
/// components expanded, checked: 400 with the problems when it cannot run.
pub async fn runnable(store: &crate::rbac::store::Store, pipeline: &PipelineRow, params: &BTreeMap<String, String>) -> Result<Definition, ApiError> {
    if pipeline.kind == "component" {
        return Err(ApiError::bad_request("A custom component runs inside a pipeline: drop it on a pipeline's canvas"));
    }
    let def: Definition = serde_json::from_value(pipeline.definition.clone()).map_err(|e| ApiError::bad_request(format!("The saved definition is invalid: {e}")))?;
    let def = def.with_parameters(params);
    let def = expanded(store, pipeline.workspace_id, &def).await?.definition;
    let errors: Vec<_> = def.validate().into_iter().filter(|p| p.level == "error").collect();
    if !errors.is_empty() {
        let first = errors[0].message.clone();
        return Err(ApiError::bad_request(format!("The pipeline cannot run: {first}")).with_problems(json!(errors)));
    }
    Ok(def)
}

/// Queues a run of `pipeline` as the user of `ctx`; its id.
pub async fn start(state: &AppState, ctx: RequestContext, pipeline: &PipelineRow, params: BTreeMap<String, String>, trigger: &'static str) -> Result<Uuid, ApiError> {
    let rbac = state.rbac.clone().ok_or_else(crate::rbac::unavailable)?;
    let def = runnable(&rbac.store, pipeline, &params).await?;
    let id = Uuid::now_v7();
    let user = ctx.user.clone().unwrap_or_default();
    let username = ctx.username.clone().unwrap_or_else(|| user.clone());
    let definition = serde_json::to_value(&def).unwrap_or_default();
    store::insert_run(
        &rbac.store,
        store::NewRun { id, pipeline, definition: &definition, trigger, user: &user, username: &username, params: &json!(params) },
    )
    .await
    .map_err(store_failed)?;
    let active = Active {
        progress: Shared::default(),
        cancel: Arc::new(Cancel::default()),
        done: Arc::new(Notify::new()),
        status: Arc::new(Mutex::new("queued")),
        workspace: pipeline.workspace_id,
    };
    manager().active.lock().unwrap_or_else(|e| e.into_inner()).insert(id, active.clone());
    let names = Names { pipeline: pipeline.name.clone(), run: id.to_string(), started: Utc::now() };
    let io = Arc::new(ServerIo { state: state.clone(), ctx, workspace: pipeline.workspace_id });
    let store = rbac.clone();
    tokio::spawn(async move {
        execute(store, id, def, io, names, active).await;
        manager().active.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    });
    Ok(id)
}

async fn save(rbac: &crate::rbac::Rbac, id: Uuid, mut u: RunUpdate, status: Option<&'static str>, started: bool, finished: bool, error: Option<String>) {
    u.status = status;
    u.started = started;
    u.finished = finished;
    u.error = error;
    for attempt in 0..3 {
        match store::update_run(&rbac.store, id, &u).await {
            Ok(()) => return,
            Err(e) if attempt == 2 => tracing::error!("pipeline run {id}: cannot save its progress: {e}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

async fn execute(rbac: Arc<crate::rbac::Rbac>, id: Uuid, def: Definition, io: Arc<ServerIo>, names: Names, active: Active) {
    let set_status = |s: &'static str| *active.status.lock().unwrap_or_else(|e| e.into_inner()) = s;
    // wait for a slot, or for a cancel while queued
    let permit = tokio::select! {
        p = manager().slots.clone().acquire_owned() => p.ok(),
        _ = active.cancel.notify.notified() => None,
    };
    let Some(_permit) = permit.filter(|_| !active.cancel.is_cancelled()) else {
        set_status("cancelled");
        save(&rbac, id, snapshot(&active.progress), Some("cancelled"), false, true, Some("Cancelled before it started".into())).await;
        active.done.notify_waiters();
        return;
    };
    set_status("running");
    engine::log(&active.progress, "info", None, format!("Run started ({} components)", def.nodes.len()));
    save(&rbac, id, snapshot(&active.progress), Some("running"), true, false, None).await;

    // the progress is saved every second while the run goes on
    let flusher = {
        let rbac = rbac.clone();
        let progress = active.progress.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.tick().await;
            loop {
                tick.tick().await;
                save(&rbac, id, snapshot(&progress), None, false, false, None).await;
            }
        })
    };

    let streaming = def.mode == Mode::Streaming;
    let timeout = Duration::from_secs(def.settings.timeout_seconds.clamp(1, 7 * 24 * 3600));
    let partitioned = !streaming && def.settings.partition.is_some();
    // dropped on a cancel or the timeout: its partitions stop with it
    let result = if partitioned {
        tokio::select! {
            r = super::partitioned::run(io, def, active.progress.clone(), names, work_dir(id)) => r,
            _ = active.cancel.notify.notified() => Err("Cancelled".to_string()),
            _ = tokio::time::sleep(timeout) => Err(format!("Stopped after its timeout ({} s)", timeout.as_secs())),
        }
    } else {
        match Executor::new(io, def, active.progress.clone(), names, false, work_dir(id)) {
        Err(e) => Err(e),
        Ok(mut ex) => {
            let interrupt = ex.interrupter();
            if streaming {
                streaming::run(&mut ex, &active.cancel).await
            } else {
                tokio::select! {
                    r = ex.run(None) => r,
                    _ = active.cancel.notify.notified() => {
                        interrupt.interrupt();
                        Err("Cancelled".to_string())
                    }
                    _ = tokio::time::sleep(timeout) => {
                        interrupt.interrupt();
                        Err(format!("Stopped after its timeout ({} s)", timeout.as_secs()))
                    }
                }
            }
        }
        }
    };
    flusher.abort();
    let cancelled = active.cancel.is_cancelled();
    let (status, error) = match (&result, cancelled) {
        (_, true) if !streaming => ("cancelled", Some("Cancelled".to_string())),
        (Ok(()), _) => ("succeeded", None),
        (Err(e), true) => ("cancelled", Some(e.clone())),
        (Err(e), false) => ("failed", Some(e.clone())),
    };
    {
        let mut p = active.progress.lock().unwrap_or_else(|e| e.into_inner());
        for m in p.nodes.values_mut() {
            if m.status == "running" || (m.status == "pending" && status != "succeeded") {
                m.status = if status == "cancelled" { "cancelled".into() } else { "skipped".into() };
            }
        }
    }
    let message = match &error {
        Some(e) => format!("Run {status}: {e}"),
        None => "Run succeeded".to_string(),
    };
    engine::log(&active.progress, if status == "failed" { "error" } else { "info" }, None, message);
    set_status(status);
    save(&rbac, id, snapshot(&active.progress), Some(status), false, true, error).await;
    active.done.notify_waiters();
}

/// What the API adds to a saved run while it runs here: its live progress.
pub fn live(run: Uuid, saved: &mut Value) {
    let Some(a) = manager().active.lock().unwrap_or_else(|e| e.into_inner()).get(&run).cloned() else { return };
    let u = snapshot(&a.progress);
    let status = *a.status.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(status, "queued" | "running") {
        saved["status"] = json!(status);
        saved["rowsRead"] = json!(u.rows_read);
        saved["rowsWritten"] = json!(u.rows_written);
        saved["bytesWritten"] = json!(u.bytes_written);
        saved["nodes"] = u.nodes;
        if saved.get("logs").is_some() {
            saved["logs"] = u.logs;
            saved["outputs"] = u.outputs;
        }
        if let Some(s) = u.stream {
            saved["eventsPerSecond"] = s["eventsPerSecond"].clone();
            saved["stream"] = s;
        }
        if let Some(s) = u.stats {
            saved["stats"] = s;
        }
    }
}

/// Asks a run to stop: false when it does not run in this process (the
/// caller then closes it in the store).
pub fn cancel(run: Uuid) -> bool {
    match manager().active.lock().unwrap_or_else(|e| e.into_inner()).get(&run) {
        Some(a) => {
            a.cancel.cancel();
            true
        }
        None => false,
    }
}

/// Waits up to `max` for a run of this process to end.
pub async fn wait(run: Uuid, max: Duration) {
    let Some(a) = manager().active.lock().unwrap_or_else(|e| e.into_inner()).get(&run).cloned() else { return };
    let done = a.done.notified();
    tokio::pin!(done);
    done.as_mut().enable();
    if matches!(*a.status.lock().unwrap_or_else(|e| e.into_inner()), "succeeded" | "failed" | "cancelled") {
        return;
    }
    let _ = tokio::time::timeout(max, done).await;
}

/// Runs of this process in `workspace` (for tests and the stats).
pub fn active_in(workspace: Uuid) -> usize {
    manager().active.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|a| a.workspace == workspace).count()
}

// ---- schedules --------------------------------------------------------------------

/// A schedule as the API takes it.
pub fn check_schedule(s: &Value) -> Result<Value, String> {
    let kind = s["kind"].as_str().unwrap_or("");
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), json!(kind));
    match kind {
        "interval" => {
            let every = s["everyMinutes"].as_u64().ok_or("Every how many minutes?")?;
            if !(1..=10_080).contains(&every) {
                return Err("Every 1 minute to 7 days".into());
            }
            out.insert("everyMinutes".into(), json!(every));
        }
        "daily" | "weekly" => {
            let at = s["at"].as_str().unwrap_or("00:00");
            NaiveTime::parse_from_str(at, "%H:%M").map_err(|_| format!("{at} is not a time (HH:MM)"))?;
            out.insert("at".into(), json!(at));
            if kind == "weekly" {
                let days: Vec<u64> = s["days"].as_array().map(|d| d.iter().filter_map(Value::as_u64).filter(|d| *d <= 6).collect()).unwrap_or_default();
                if days.is_empty() {
                    return Err("Choose the days of the week".into());
                }
                out.insert("days".into(), json!(days));
            }
        }
        other => return Err(format!("Unknown schedule {other}: interval, daily or weekly")),
    }
    let tz = s["timezone"].as_str().filter(|t| !t.is_empty()).unwrap_or("UTC");
    tz.parse::<chrono_tz::Tz>().map_err(|_| format!("Unknown time zone {tz}"))?;
    out.insert("timezone".into(), json!(tz));
    out.insert("enabled".into(), json!(s["enabled"].as_bool().unwrap_or(true)));
    Ok(Value::Object(out))
}

/// When a schedule runs next after `after`; `None` when it is disabled.
pub fn next_run(s: &Value, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if !s["enabled"].as_bool().unwrap_or(true) {
        return None;
    }
    let tz: chrono_tz::Tz = s["timezone"].as_str().unwrap_or("UTC").parse().ok()?;
    match s["kind"].as_str()? {
        "interval" => {
            let every = s["everyMinutes"].as_i64()?.max(1) * 60;
            // aligned to the minute grid, so restarts do not shift it
            let t = after.timestamp();
            Utc.timestamp_opt((t / every + 1) * every, 0).single()
        }
        kind @ ("daily" | "weekly") => {
            let at = NaiveTime::parse_from_str(s["at"].as_str()?, "%H:%M").ok()?;
            let days: Vec<u32> = s["days"].as_array().map(|d| d.iter().filter_map(|v| v.as_u64().map(|v| v as u32)).collect()).unwrap_or_default();
            let local = after.with_timezone(&tz);
            for offset in 0..=8 {
                let date = local.date_naive() + chrono::Duration::days(offset);
                if kind == "weekly" && !days.contains(&date.weekday().num_days_from_sunday()) {
                    continue;
                }
                let Some(candidate) = tz.from_local_datetime(&date.and_time(at)).earliest() else { continue };
                let candidate = candidate.with_timezone(&Utc);
                if candidate > after {
                    return Some(candidate.with_nanosecond(0).unwrap_or(candidate));
                }
            }
            None
        }
        _ => None,
    }
}

/// The context a scheduled run runs as: the user who set the schedule,
/// checked again at each run.
async fn schedule_context(state: &AppState, pipeline: &PipelineRow) -> Result<RequestContext, String> {
    let rbac = state.rbac.as_ref().ok_or("RBAC is off")?;
    let user_id = pipeline.schedule_user.clone().ok_or("The schedule has no user")?;
    let user = rbac.store.user(&user_id).await.map_err(|e| e.to_string())?.ok_or("The user of the schedule was removed")?;
    if user.disabled {
        return Err(format!("The user of the schedule ({}) is disabled", user.username));
    }
    let platform_admin = rbac.is_platform_admin(&user.id).await.unwrap_or(false);
    let ctx = RequestContext {
        request_id: format!("pipeline-schedule-{}", Uuid::new_v4()),
        security_context: json!({ "sub": user.id, "username": user.username }),
        signed_with_playground_auth_secret: false,
        workspace: Some(pipeline.workspace_id.to_string()),
        organization: None,
        user: Some(user.id.clone()),
        username: Some(user.username.clone()),
        platform_admin,
        token_verified: true,
    };
    if !platform_admin {
        crate::rbac::enforce::workspace_permission(rbac, &ctx, "execute").await.map_err(|e| e.body.error)?;
    }
    Ok(ctx)
}

/// Fails the runs a stopped server left open, then takes due schedules
/// every 15 s and keeps the last 500 runs of each pipeline.
pub fn spawn_background(state: AppState) {
    tokio::spawn(async move {
        let Some(rbac) = state.rbac.clone() else { return };
        match store::recover(&rbac.store).await {
            Ok(0) => {}
            Ok(n) => tracing::warn!("{n} pipeline runs were open when the server stopped: marked failed"),
            Err(e) => tracing::warn!("pipeline runs: cannot recover open runs: {e}"),
        }
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        let mut rounds: u64 = 0;
        loop {
            tick.tick().await;
            rounds += 1;
            if rounds % 240 == 0 {
                if let Err(e) = store::prune(&rbac.store, env_usize("CUBE_PIPELINES_KEEP_RUNS", 500) as i64).await {
                    tracing::warn!("pipeline runs: cannot prune: {e}");
                }
            }
            let now = Utc::now();
            let due = match store::take_due(&rbac.store, now).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!("pipeline schedules: {e}");
                    continue;
                }
            };
            for p in due {
                let (Some(schedule), Some(from)) = (p.schedule.clone(), p.next_run_at) else { continue };
                let next = next_run(&schedule, now);
                match store::advance(&rbac.store, p.id, from, next).await {
                    Ok(true) => {}
                    _ => continue,
                }
                match schedule_context(&state, &p).await {
                    Ok(ctx) => {
                        if let Err(e) = start(&state, ctx, &p, BTreeMap::new(), "schedule").await {
                            tracing::warn!("pipeline {} ({}): the scheduled run did not start: {}", p.name, p.id, e.body.error);
                        }
                    }
                    Err(e) => tracing::warn!("pipeline {} ({}): the scheduled run did not start: {e}", p.name, p.id),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_are_checked() {
        assert!(check_schedule(&json!({ "kind": "interval", "everyMinutes": 0 })).is_err());
        assert!(check_schedule(&json!({ "kind": "daily", "at": "25:00" })).is_err());
        assert!(check_schedule(&json!({ "kind": "weekly", "at": "08:00", "days": [] })).is_err());
        assert!(check_schedule(&json!({ "kind": "daily", "at": "08:00", "timezone": "Mars/Base" })).is_err());
        let s = check_schedule(&json!({ "kind": "weekly", "at": "08:00", "days": [1, 3], "timezone": "America/Sao_Paulo" })).unwrap();
        assert_eq!(s["enabled"], true);
    }

    #[test]
    fn the_next_run_follows_the_schedule() {
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        // Monday 2026-12-21 10:07 UTC
        let now = at("2026-12-21T10:07:30Z");
        assert_eq!(next_run(&json!({ "kind": "interval", "everyMinutes": 15 }), now), Some(at("2026-12-21T10:15:00Z")));
        assert_eq!(next_run(&json!({ "kind": "daily", "at": "02:00", "timezone": "UTC" }), now), Some(at("2026-12-22T02:00:00Z")));
        // 08:00 in São Paulo is 11:00 UTC
        assert_eq!(next_run(&json!({ "kind": "daily", "at": "08:00", "timezone": "America/Sao_Paulo" }), now), Some(at("2026-12-21T11:00:00Z")));
        // weekly on Wednesday (3)
        assert_eq!(next_run(&json!({ "kind": "weekly", "at": "06:30", "days": [3], "timezone": "UTC" }), now), Some(at("2026-12-23T06:30:00Z")));
        assert_eq!(next_run(&json!({ "kind": "daily", "at": "02:00", "enabled": false }), now), None);
    }
}
