//! `/cube-system/v1/metrics`: the server's performance over the last hour,
//! for the Playground's Dashboard (platform admins only), and the
//! middleware that records every request into it.

use std::time::Instant;

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::metrics;

pub const PATH: &str = "/cube-system/v1/metrics";

pub async fn snapshot() -> impl IntoResponse {
    Json(metrics::global().snapshot())
}

/// Records the request's route, status and latency. The Dashboard's own
/// polling is left out, so watching does not change what is watched.
pub async fn record(request: Request, next: Next) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "static".to_string());
    if route == PATH {
        return next.run(request).await;
    }
    let m = metrics::global();
    let started = Instant::now();
    m.begin();
    let response = next.run(request).await;
    m.end();
    m.record(&route, response.status().as_u16(), started.elapsed());
    response
}
