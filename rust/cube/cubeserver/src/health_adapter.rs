//! [`HealthService`] backed by the `cubedriver` and `cubeorch` crates — the
//! Rust replacement for the `/readyz` and `/livez` probes of the Node.js
//! gateway (`ApiGateway.readiness` / `ApiGateway.liveness`), which test the
//! data source and the orchestrator connections.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use cubedriver::Driver;
use cubeorch::{DriverFactory, QueryOrchestrator};
use tokio::sync::Mutex;

use crate::services::HealthService;

/// Tests the connection of every configured data source, plus the
/// orchestrator's own store (the cache driver).
///
/// Drivers are built on the first probe rather than at start-up, so a server
/// whose database is still coming up boots and reports `DOWN` until the
/// database answers, instead of failing to start. Each driver is then kept,
/// so a probe every few seconds reuses one connection pool per data source
/// rather than building a new one every time.
pub struct DriverHealthService {
    /// Data source names, in declaration order; `default` first.
    data_sources: Vec<String>,
    factory: DriverFactory,
    /// Tests the orchestrator's store, as `testOrchestratorConnections` does.
    orchestrator: Option<Arc<QueryOrchestrator>>,
    /// `standalone` in Node.js: readiness only probes the data sources when
    /// this server owns the orchestrator.
    standalone: bool,
    drivers: Mutex<HashMap<String, Arc<dyn Driver>>>,
}

impl std::fmt::Debug for DriverHealthService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverHealthService")
            .field("data_sources", &self.data_sources)
            .field("orchestrator", &self.orchestrator.is_some())
            .field("standalone", &self.standalone)
            .finish()
    }
}

impl DriverHealthService {
    pub fn new(
        data_sources: Vec<String>,
        factory: DriverFactory,
        orchestrator: Option<Arc<QueryOrchestrator>>,
        standalone: bool,
    ) -> Self {
        // A deployment configured only through the environment declares no
        // data source by name, but it still has the default one.
        let data_sources = if data_sources.is_empty() {
            vec!["default".to_string()]
        } else {
            data_sources
        };

        Self {
            data_sources,
            factory,
            orchestrator,
            standalone,
            drivers: Mutex::new(HashMap::new()),
        }
    }

    /// The driver of `data_source`, built once and kept.
    async fn driver(&self, data_source: &str) -> Result<Arc<dyn Driver>, String> {
        if let Some(driver) = self.drivers.lock().await.get(data_source) {
            return Ok(Arc::clone(driver));
        }

        // Built outside the lock: creating a driver reads the environment and
        // can block, and two probes racing here cost one extra pool at worst.
        let driver = (self.factory)(data_source.to_string())
            .await
            .map_err(|e| format!("{data_source}: {e}"))?;

        Ok(Arc::clone(
            self.drivers
                .lock()
                .await
                .entry(data_source.to_string())
                .or_insert(driver),
        ))
    }

    /// Each data source's [`Driver::health_check`], within its
    /// [`Driver::test_connection_timeout`]: the usual connection test for a
    /// database; a local check for a connector whose test would spend a
    /// remote API's quota (`ga4`, `youtube`), so frequent or anonymous probes
    /// cost nothing and a slow API does not take the server down. A degraded
    /// source (its last refresh failed, its previous data still answers) is
    /// logged, not reported down.
    async fn test_data_sources(&self) -> Result<(), String> {
        for name in &self.data_sources {
            let driver = self.driver(name).await?;
            let timeout = driver.test_connection_timeout();
            match tokio::time::timeout(timeout, driver.health_check()).await {
                Ok(Ok(None)) => {}
                Ok(Ok(Some(note))) => tracing::debug!("Health: {name} is degraded: {note}"),
                Ok(Err(e)) => return Err(format!("{name}: {e}")),
                Err(_) => {
                    return Err(format!(
                        "{name}: no answer in {} s",
                        timeout.as_secs_f64()
                    ))
                }
            }
        }
        Ok(())
    }

    async fn test_orchestrator(&self) -> Result<(), String> {
        match &self.orchestrator {
            Some(orchestrator) => orchestrator
                .test_connections()
                .await
                .map_err(|e| format!("orchestrator: {e}")),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl HealthService for DriverHealthService {
    /// Node.js probes only the `default` data source here and leaves a
    /// `todo: test other data sources`; readiness that ignores a configured
    /// source would report `HEALTH` while queries against it fail, so every
    /// data source is probed. Recorded in `MIGRATION.md`.
    async fn readiness(&self) -> Result<(), String> {
        if !self.standalone {
            return Ok(());
        }

        self.test_data_sources().await?;
        self.test_orchestrator().await
    }

    async fn liveness(&self) -> Result<(), String> {
        self.test_data_sources().await?;
        self.test_orchestrator().await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cubedriver::{DriverConfig, DriverError, QueryOptions, QueryResult};
    use cubeorch::OrchError;
    use serde_json::Value;

    use super::*;

    /// A driver that only answers `test_connection`, either way.
    struct FakeDriver {
        config: DriverConfig,
        reachable: bool,
    }

    #[async_trait]
    impl Driver for FakeDriver {
        fn config(&self) -> &DriverConfig {
            &self.config
        }

        async fn test_connection(&self) -> cubedriver::Result<()> {
            if self.reachable {
                Ok(())
            } else {
                Err(DriverError::Connection {
                    pool_name: "default".to_string(),
                    message: "connection refused".to_string(),
                })
            }
        }

        async fn query(
            &self,
            _sql: &str,
            _params: &[Value],
            _options: &QueryOptions,
        ) -> cubedriver::Result<QueryResult> {
            unreachable!("the probes never run a query")
        }
    }

    /// A driver whose connection test would spend a remote quota: the
    /// probes must use its health check, and wait for it a bounded time.
    struct QuotaDriver {
        config: DriverConfig,
        tests: Arc<AtomicUsize>,
        health: Option<Option<String>>,
    }

    #[async_trait]
    impl Driver for QuotaDriver {
        fn config(&self) -> &DriverConfig {
            &self.config
        }

        async fn test_connection(&self) -> cubedriver::Result<()> {
            self.tests.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn health_check(&self) -> cubedriver::Result<Option<String>> {
            match &self.health {
                Some(note) => Ok(note.clone()),
                None => std::future::pending().await,
            }
        }

        fn test_connection_timeout(&self) -> std::time::Duration {
            std::time::Duration::from_millis(100)
        }

        async fn query(
            &self,
            _sql: &str,
            _params: &[Value],
            _options: &QueryOptions,
        ) -> cubedriver::Result<QueryResult> {
            unreachable!("the probes never run a query")
        }
    }

    fn quota_factory(tests: Arc<AtomicUsize>, health: Option<Option<String>>) -> DriverFactory {
        Arc::new(move |_data_source: String| {
            let tests = Arc::clone(&tests);
            let health = health.clone();
            Box::pin(async move {
                Ok(Arc::new(QuotaDriver {
                    config: DriverConfig::default(),
                    tests,
                    health,
                }) as Arc<dyn Driver>)
            })
        })
    }

    #[tokio::test]
    async fn the_probes_use_the_health_check_not_the_connection_test() {
        let tests = Arc::new(AtomicUsize::new(0));
        let service = service(quota_factory(Arc::clone(&tests), Some(None)));
        for _ in 0..5 {
            service.readiness().await.expect("healthy");
            service.liveness().await.expect("healthy");
        }
        assert_eq!(tests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_degraded_data_source_is_still_up() {
        let tests = Arc::new(AtomicUsize::new(0));
        let service = service(quota_factory(
            Arc::clone(&tests),
            Some(Some("the last refresh failed".to_string())),
        ));
        service.readiness().await.expect("degraded is up");
        service.liveness().await.expect("degraded is up");
    }

    #[tokio::test]
    async fn a_hanging_health_check_is_down_within_its_timeout() {
        let service = service(quota_factory(Arc::new(AtomicUsize::new(0)), None));
        let started = std::time::Instant::now();
        let error = service.liveness().await.expect_err("liveness must fail");
        assert!(error.contains("no answer"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// Counts how many drivers it built, to prove they are reused.
    fn factory(reachable: bool, built: Arc<AtomicUsize>) -> DriverFactory {
        Arc::new(move |_data_source: String| {
            let built = Arc::clone(&built);
            Box::pin(async move {
                built.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(FakeDriver {
                    config: DriverConfig::default(),
                    reachable,
                }) as Arc<dyn Driver>)
            })
        })
    }

    fn failing_factory() -> DriverFactory {
        Arc::new(|data_source: String| {
            Box::pin(async move {
                Err(OrchError::Driver(format!(
                    "CUBEJS_DB_TYPE is not set for the {data_source} data source"
                )))
            })
        })
    }

    fn service(factory: DriverFactory) -> DriverHealthService {
        DriverHealthService::new(vec!["default".to_string()], factory, None, true)
    }

    #[tokio::test]
    async fn a_reachable_data_source_is_healthy() {
        let service = service(factory(true, Arc::new(AtomicUsize::new(0))));

        assert!(service.readiness().await.is_ok());
        assert!(service.liveness().await.is_ok());
    }

    /// The defect this replaced: the binary wired a service that always
    /// answered healthy, so both probes returned 200 with the database down.
    #[tokio::test]
    async fn an_unreachable_data_source_is_reported_down() {
        let service = service(factory(false, Arc::new(AtomicUsize::new(0))));

        let error = service.readiness().await.expect_err("readiness must fail");
        assert!(error.contains("default"), "{error}");
        assert!(error.contains("connection refused"), "{error}");
        assert!(service.liveness().await.is_err());
    }

    #[tokio::test]
    async fn a_driver_that_cannot_be_built_is_reported_down() {
        let service = service(failing_factory());

        let error = service.liveness().await.expect_err("liveness must fail");
        assert!(error.contains("CUBEJS_DB_TYPE"), "{error}");
    }

    #[tokio::test]
    async fn the_driver_is_built_once_and_reused_across_probes() {
        let built = Arc::new(AtomicUsize::new(0));
        let service = service(factory(true, Arc::clone(&built)));

        for _ in 0..5 {
            service.liveness().await.expect("healthy");
        }

        assert_eq!(built.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn every_configured_data_source_is_probed() {
        let built = Arc::new(AtomicUsize::new(0));
        let service = DriverHealthService::new(
            vec!["default".to_string(), "warehouse".to_string()],
            factory(true, Arc::clone(&built)),
            None,
            true,
        );

        service.readiness().await.expect("healthy");
        assert_eq!(built.load(Ordering::SeqCst), 2);
    }

    /// An API-only server does not own the orchestrator, so readiness says
    /// only that the process is up, as `standalone` does in Node.js.
    #[tokio::test]
    async fn readiness_skips_the_database_when_the_server_is_not_standalone() {
        let built = Arc::new(AtomicUsize::new(0));
        let service = DriverHealthService::new(
            vec!["default".to_string()],
            factory(false, Arc::clone(&built)),
            None,
            false,
        );

        assert!(service.readiness().await.is_ok());
        assert_eq!(built.load(Ordering::SeqCst), 0);
        // Liveness still probes.
        assert!(service.liveness().await.is_err());
    }

    #[tokio::test]
    async fn an_empty_data_source_list_still_probes_the_default_one() {
        let built = Arc::new(AtomicUsize::new(0));
        let service =
            DriverHealthService::new(Vec::new(), factory(true, Arc::clone(&built)), None, true);

        service.liveness().await.expect("healthy");
        assert_eq!(built.load(Ordering::SeqCst), 1);
    }
}
