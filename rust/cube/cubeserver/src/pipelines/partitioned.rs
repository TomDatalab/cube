//! A partitioned run: the files of one file source are cut into groups;
//! each group runs the whole pipeline on a DuckDB of its own, a few groups
//! at the same time, so reading, transforming and writing of different
//! groups overlap and memory stays bounded by the group, not by the day.
//!
//! The first group runs alone: it prepares the destinations (a table
//! replaced, emptied or created), the next ones append, as the windows of a
//! stream do. Each group's files are written with its label (`p00001`).
//! Notifications are sent once, when every group is done or one failed;
//! the first failure stops the run.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt;

use super::definition::{display, Definition, Partition};
use super::engine::{is_notification, log, source_place, Executor, Io, Names, Partitions, Shared, SourceFile, MAX_LISTED_FILES};

/// The label of the partition `i` (from 0), in its files' names.
pub fn label(i: usize) -> String {
    format!("p{:05}", i + 1)
}

/// MiB of memory of this machine, 0 when unknown.
fn memory_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| m.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|kb| kb.parse::<u64>().ok()))
        .map(|kb| kb / 1024)
        .unwrap_or(0)
}

/// The settings of one partition's DuckDB: the run's threads and memory
/// shared by the partitions that run at the same time.
pub fn partition_definition(def: &Definition, p: &Partition) -> Definition {
    let parallel = p.parallel.max(1);
    let mut d = def.clone();
    let cores = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    d.settings.threads = if def.settings.threads > 0 { (def.settings.threads / parallel).max(1) } else { (cores / parallel).max(1) };
    let memory = if def.settings.memory_limit_mb > 0 { def.settings.memory_limit_mb } else { memory_mb() * 7 / 10 };
    d.settings.memory_limit_mb = if memory > 0 { (memory / parallel as u64).max(256) } else { 0 };
    d.settings.partition = None;
    d
}

fn update(progress: &Shared, f: impl FnOnce(&mut Partitions)) {
    let mut p = progress.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parts) = p.partitions.as_mut() {
        f(parts);
    }
}

/// Runs `def`, partitioned as its settings say, in the directory `dir`.
pub async fn run(io: Arc<dyn Io>, def: Definition, progress: Shared, names: Names, dir: PathBuf) -> Result<(), String> {
    let p = def.settings.partition.clone().ok_or("The pipeline is not partitioned")?;
    let source = def.node(&p.source).cloned().ok_or("The partitioned source is not in the pipeline")?;
    let listed = Instant::now();
    let files = io.list_source_files(&source, MAX_LISTED_FILES).await.map_err(|e| format!("{}: {e}", display(&source)))?;
    if files.is_empty() {
        return Err(format!("{}: no file at {}", display(&source), source_place(&source)));
    }
    let per = p.files_per_partition.max(1) as usize;
    let groups: Vec<Vec<SourceFile>> = files.chunks(per).map(|c| c.to_vec()).collect();
    let parallel = (p.parallel.max(1) as usize).min(groups.len());
    let bytes: u64 = files.iter().map(|f| f.size).sum();
    {
        let mut pr = progress.lock().unwrap_or_else(|e| e.into_inner());
        pr.partitions = Some(Partitions { total: groups.len() as u64, parallel: parallel as u64, files: files.len() as u64, bytes, ..Default::default() });
        pr.stages.read_ms += listed.elapsed().as_millis() as u64;
    }
    log(
        &progress,
        "info",
        Some(&source.id),
        format!(
            "{}: {} files ({:.1} GB) in {} partitions, {parallel} at the same time",
            display(&source),
            files.len(),
            bytes as f64 / 1e9,
            groups.len()
        ),
    );
    let part_def = partition_definition(&def, &p);
    let total = groups.len();
    let run_one = |i: usize, group: Vec<SourceFile>| {
        let (io, part_def, progress, names, dir, source_id) = (io.clone(), part_def.clone(), progress.clone(), names.clone(), dir.clone(), source.id.clone());
        async move {
            update(&progress, |x| x.running += 1);
            let started = Instant::now();
            let first = group.first().map(|f| f.name.clone()).unwrap_or_default();
            let count = group.len();
            let result = async {
                let mut ex = Executor::new(io, part_def, progress.clone(), names, false, dir.join(label(i)))?;
                ex.window = Some(label(i));
                ex.partition_files = Some((source_id, group));
                ex.run(None).await
            }
            .await;
            update(&progress, |x| {
                x.running -= 1;
                if result.is_ok() {
                    x.done += 1;
                } else {
                    x.failed += 1;
                }
            });
            let what = if count == 1 { first } else { format!("{first} and {} more", count - 1) };
            match result {
                Ok(()) => {
                    log(&progress, "info", None, format!("Partition {}/{total} ({what}) done in {} ms", i + 1, started.elapsed().as_millis()));
                    Ok(())
                }
                Err(e) => Err(format!("Partition {}/{total} ({what}): {e}", i + 1)),
            }
        }
    };
    let mut groups = groups.into_iter().enumerate();
    let result = async {
        // the first one alone: it prepares the destinations
        if let Some((i, g)) = groups.next() {
            run_one(i, g).await?;
        }
        let mut rest = futures::stream::iter(groups.map(|(i, g)| run_one(i, g))).buffer_unordered(parallel);
        while let Some(r) = rest.next().await {
            r?;
        }
        Ok::<(), String>(())
    }
    .await;
    // the notifications, once
    let notifications: Vec<String> = def.nodes.iter().filter(|n| is_notification(n)).map(|n| n.id.clone()).collect();
    let mut ex = Executor::new(io, def, progress.clone(), names, false, dir.join("notify"))?;
    match result {
        Ok(()) => {
            if !notifications.is_empty() {
                ex.run(Some(&notifications)).await?;
            }
            Ok(())
        }
        Err(e) => {
            {
                let mut pr = progress.lock().unwrap_or_else(|e| e.into_inner());
                for m in pr.nodes.values_mut() {
                    if m.status == "pending" || m.status == "running" {
                        m.status = "skipped".into();
                    }
                }
            }
            ex.notify_failure(&e).await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bytes::Bytes;
    use serde_json::{json, Value};

    use super::run;
    use crate::pipelines::definition::Definition;
    use crate::pipelines::engine::tests::{names, workdir, FakeIo};
    use crate::pipelines::engine::Shared;

    fn pipeline(when: &str) -> Definition {
        let d: Value = json!({
            "settings": { "partition": { "source": "src", "filesPerPartition": 1, "parallel": 2 } },
            "nodes": [
                { "id": "src", "type": "source.storage", "config": { "path": "raw/a*.csv", "format": "csv" } },
                { "id": "f", "type": "transform.filter", "config": { "mode": "sql", "condition": "CAST(v AS INTEGER) > 0" } },
                { "id": "file", "type": "sink.storage", "config": { "folder": "out", "format": "csv", "fileName": "{pipeline}" } },
                { "id": "tb", "type": "sink.connection", "config": { "connection": "warehouse", "table": "public.t", "mode": "replace" } },
                { "id": "mail", "type": "notify.email", "config": { "to": "ops@example.com", "when": when } }
            ],
            "edges": [
                { "from": "src", "to": "f" },
                { "from": "f", "to": "file" },
                { "from": "f", "to": "tb" }
            ]
        });
        let def: Definition = serde_json::from_value(d).unwrap();
        assert_eq!(def.validate().into_iter().filter(|p| p.level == "error").count(), 0, "{:?}", def.validate());
        def
    }

    fn io(second: &str) -> Arc<FakeIo> {
        let io = Arc::new(FakeIo::default());
        let mut f = io.files.lock().unwrap();
        f.insert("raw/a1.csv".into(), Bytes::from("v\n1\n2\n"));
        f.insert("raw/a2.csv".into(), Bytes::from(second.to_string()));
        f.insert("raw/a3.csv".into(), Bytes::from("v\n4\n5\n6\n"));
        f.insert("raw/b.csv".into(), Bytes::from("v\n100\n"));
        drop(f);
        io
    }

    #[tokio::test]
    async fn each_file_runs_the_pipeline_and_the_first_prepares_the_table() {
        let io = io("v\n3\n");
        let progress: Shared = Default::default();
        run(io.clone(), pipeline("success"), progress.clone(), names(), workdir()).await.unwrap();
        let files = io.files.lock().unwrap().keys().cloned().collect::<Vec<_>>();
        for p in ["p00001", "p00002", "p00003"] {
            assert!(files.contains(&format!("out/Test-{p}.csv")), "{files:?}");
        }
        assert!(!files.iter().any(|f| f.starts_with("out/") && f.contains("p00004")));
        let statements = io.statements.lock().unwrap().clone();
        assert_eq!(statements.iter().filter(|s| s.contains("DROP TABLE")).count(), 1, "{statements:?}");
        assert_eq!(io.mails.lock().unwrap().len(), 1);
        let p = progress.lock().unwrap();
        let parts = p.partitions.clone().unwrap();
        assert_eq!((parts.total, parts.done, parts.failed, parts.running, parts.parallel, parts.files), (3, 3, 0, 0, 2, 3));
        assert_eq!(p.rows_read, 6);
        assert_eq!(p.rows_written, 12);
        assert_eq!(p.nodes["src"].rows, Some(6));
        assert_eq!(p.nodes["src"].windows, 3);
        assert_eq!(p.nodes["mail"].status, "succeeded");
    }

    #[tokio::test]
    async fn partitioned_headers_run_reads_every_file_once() {
        let io = Arc::new(FakeIo::default());
        for i in 1..=5 {
            io.headers.lock().unwrap().insert(format!("das_x/{i}.h5"), Ok(json!({ "attributes": {}, "datasets": {} })));
        }
        let d: Value = json!({
            "settings": { "partition": { "source": "src", "filesPerPartition": 2, "parallel": 2 } },
            "nodes": [
                { "id": "src", "type": "source.azure", "config": { "connection": "az", "container": "data", "pattern": "*.h5", "read": "headers" } },
                { "id": "tb", "type": "sink.connection", "config": { "connection": "warehouse", "table": "public.h", "mode": "replace" } }
            ],
            "edges": [{ "from": "src", "to": "tb" }]
        });
        let def: Definition = serde_json::from_value(d).unwrap();
        assert_eq!(def.validate().into_iter().filter(|p| p.level == "error").count(), 0, "{:?}", def.validate());
        let progress: Shared = Default::default();
        run(io.clone(), def, progress.clone(), names(), workdir()).await.unwrap();
        let mut reads = io.header_reads.lock().unwrap().clone();
        reads.sort();
        assert_eq!(reads, (1..=5).map(|i| format!("das_x/{i}.h5")).collect::<Vec<_>>());
        let p = progress.lock().unwrap();
        assert_eq!(p.partitions.as_ref().unwrap().total, 3);
        assert_eq!(p.rows_written, 5);
        assert_eq!(io.fetches.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_failed_partition_stops_the_run_and_is_notified_once() {
        let io = io("v\nx\n");
        let progress: Shared = Default::default();
        let e = run(io.clone(), pipeline("failure"), progress.clone(), names(), workdir()).await.unwrap_err();
        assert!(e.starts_with("Partition 2/3 (raw/a2.csv)"), "{e}");
        assert_eq!(io.mails.lock().unwrap().len(), 1);
        let p = progress.lock().unwrap();
        assert!(p.partitions.as_ref().unwrap().failed >= 1);
        assert_eq!(p.nodes["mail"].status, "succeeded");
    }

    #[test]
    fn a_partition_shares_the_threads_and_memory_of_the_run() {
        let mut def = pipeline("success");
        def.settings.threads = 16;
        def.settings.memory_limit_mb = 8000;
        let p = def.settings.partition.clone().unwrap();
        let d = super::partition_definition(&def, &p);
        assert_eq!((d.settings.threads, d.settings.memory_limit_mb, d.settings.partition.is_none()), (8, 4000, true));
    }

    #[test]
    fn only_a_file_source_of_a_batch_pipeline_is_partitioned() {
        let mut def = pipeline("success");
        def.settings.partition.as_mut().unwrap().source = "f".into();
        assert!(def.validate().iter().any(|p| p.message.starts_with("Partition by the files")));
        let mut def = pipeline("success");
        def.settings.partition.as_mut().unwrap().parallel = 0;
        assert!(def.validate().iter().any(|p| p.message.starts_with("Partitions at the same time")));
    }
}
