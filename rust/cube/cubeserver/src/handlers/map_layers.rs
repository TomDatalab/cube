//! `GET /v1/map-layers/:key?bbox=...`: a tile of a public map layer whose
//! server does not let a browser read it (no CORS), fetched here. Only the
//! layers listed below, only as images of a Web Mercator box: never a URL
//! the caller chose.

use std::sync::OnceLock;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{header, StatusCode};
use axum::response::Response;
use serde::Deserialize;

use crate::error::ApiError;

/// A layer: its ArcGIS MapServer and the sublayers it shows.
pub struct MapLayer {
    pub key: &'static str,
    pub service: &'static str,
    pub layers: &'static str,
}

const ANEEL: &str = "https://sigel.aneel.gov.br/arcgis/rest/services/PORTAL";

/// ANEEL's SIGEL (Brazil's power sector).
pub const MAP_LAYERS: &[MapLayer] = &[
    MapLayer { key: "wind", service: "Parques_E%C3%B3licos", layers: "show:0,2,3,4" },
    MapLayer { key: "solar", service: "UFV", layers: "show:0,2" },
    MapLayer { key: "power-plants", service: "Mapa_Empreendimentos_Gera%C3%A7%C3%A3o", layers: "show:0,1,2,3,4,5,6,7" },
    MapLayer { key: "transmission", service: "Transmiss%C3%A3o", layers: "show:0,2" },
];

/// Half the side of the Web Mercator square (EPSG:3857), in meters.
const WORLD: f64 = 20_037_508.342_789_244;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct TileParams {
    pub bbox: Option<String>,
}

/// The box asked: four finite numbers (west, south, east, north) inside the
/// Web Mercator square, not empty.
pub fn parse_bbox(raw: &str) -> Option<[f64; 4]> {
    let parts: Vec<f64> = raw
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .ok()?;
    let [w, s, e, n]: [f64; 4] = parts.try_into().ok()?;
    let inside = |v: f64| v.is_finite() && v.abs() <= WORLD * 1.0001;
    (inside(w) && inside(s) && inside(e) && inside(n) && w < e && s < n).then_some([w, s, e, n])
}

/// The upstream image of a layer's box, or `None` for a layer not listed.
pub fn upstream_url(key: &str, bbox: [f64; 4]) -> Option<String> {
    let layer = MAP_LAYERS.iter().find(|l| l.key == key)?;
    let [w, s, e, n] = bbox;
    Some(format!(
        "{ANEEL}/{}/MapServer/export?bbox={w},{s},{e},{n}&bboxSR=3857&imageSR=3857&size=256,256&format=png32&transparent=true&f=image&layers={}",
        layer.service, layer.layers
    ))
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("cube-map-layers")
            .build()
            .expect("an HTTP client")
    })
}

pub async fn tile(
    Path(key): Path<String>,
    Query(params): Query<TileParams>,
) -> Result<Response, ApiError> {
    let bbox = params
        .bbox
        .as_deref()
        .and_then(parse_bbox)
        .ok_or_else(|| ApiError::bad_request("bbox must be west,south,east,north in EPSG:3857"))?;
    let url = upstream_url(&key, bbox).ok_or_else(|| ApiError::not_found(format!("No map layer {key}")))?;
    let unavailable = || ApiError::new(StatusCode::BAD_GATEWAY, "The map layer's server did not answer");
    let answer = client().get(&url).send().await.map_err(|e| {
        tracing::warn!("Map layer {key}: {e}");
        unavailable()
    })?;
    let is_image = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("image/"));
    if !answer.status().is_success() || !is_image {
        tracing::warn!("Map layer {key}: {} from its server", answer.status());
        return Err(unavailable());
    }
    let bytes = answer.bytes().await.map_err(|_| unavailable())?;
    if bytes.len() > MAX_BYTES {
        return Err(unavailable());
    }
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .body(Body::from(bytes))
        .map_err(|_| ApiError::internal())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_four_numbers_inside_web_mercator() {
        assert_eq!(parse_bbox("-5009377,-2504688,-3757032,-1252344"), Some([-5009377.0, -2504688.0, -3757032.0, -1252344.0]));
        assert_eq!(parse_bbox("1,2,3"), None);
        assert_eq!(parse_bbox("1,2,3,4,5"), None);
        assert_eq!(parse_bbox("a,2,3,4"), None);
        assert_eq!(parse_bbox("NaN,2,3,4"), None);
        assert_eq!(parse_bbox("0,0,1e9,1"), None);
        assert_eq!(parse_bbox("5,0,1,1"), None);
    }

    #[test]
    fn only_the_listed_layers_reach_their_server() {
        let url = upstream_url("wind", [-1.0, -2.0, 3.0, 4.0]).unwrap();
        assert!(url.starts_with("https://sigel.aneel.gov.br/arcgis/rest/services/PORTAL/Parques_E%C3%B3licos/MapServer/export?"));
        assert!(url.contains("bbox=-1,-2,3,4&bboxSR=3857&imageSR=3857"));
        assert!(url.contains("layers=show:0,2,3,4"));
        assert!(upstream_url("transmission", [0.0, 0.0, 1.0, 1.0]).is_some());
        assert_eq!(upstream_url("../../etc", [0.0, 0.0, 1.0, 1.0]), None);
        assert_eq!(upstream_url("https://evil.example", [0.0, 0.0, 1.0, 1.0]), None);
    }
}
