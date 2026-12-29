//! Expose archive-backed situation snapshots and activity through authenticated routes.
use super::super::types::{AppState, GeoJsonFeature, archive_product_raw_url, archive_product_url};
use super::support::{archive_service, map_archive_error};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use emwin_service::{
    SituationBounds, SituationHotspotsQuery, SituationLayer, SituationLayerQuery, SituationSummary,
    SituationSummaryQuery,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};

/// GeoJSON with a generation timestamp and an optional layer name.
#[derive(Serialize, ToSchema)]
pub(crate) struct SituationCollection {
    /// GeoJSON collection type.
    #[serde(rename = "type")]
    kind: &'static str,
    /// UTC time used to resolve request defaults.
    generated_at: DateTime<Utc>,
    /// Map layer name, absent for hotspots.
    #[serde(skip_serializing_if = "Option::is_none")]
    layer: Option<SituationLayer>,
    /// Ordered map or cell features.
    features: Vec<GeoJsonFeature>,
}

/// Transient point in geographic coordinates.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
#[serde(deny_unknown_fields)]
pub(super) struct PointParams {
    /// North-positive latitude.
    lat: f64,
    /// East-positive longitude.
    lon: f64,
    /// Later snapshot.
    at: Option<DateTime<Utc>>,
    /// Earlier snapshot.
    since: Option<DateTime<Utc>>,
}

/// Compare active warnings at two instants without predicting safety.
#[utoipa::path(get,path="/v1/situation/point",tag="situation",params(PointParams),security(("bearer_auth"=[])),
    responses((status=200, description="Coverage at two instants",body=emwin_service::PointContext),
    (status=400,description="Invalid point or interval"),(status=401,description="Authorization required"),(status=503,description="Archive unavailable")))]
pub(super) async fn point_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<PointParams>,
) -> Result<Json<emwin_service::PointContext>, (StatusCode, String)> {
    // Resolve default times before entering the archive.
    let query =
        emwin_service::PointContextQuery::new(q.lat, q.lon, q.at.unwrap_or_else(Utc::now), q.since)
            .map_err(map_archive_error)?;
    archive_service(&state)?
        .get_point_context(query)
        .await
        .map(Json)
        .map_err(map_archive_error)
}

/// Accepted parameters for the layer request.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
#[serde(deny_unknown_fields)]
pub(super) struct LayerParams {
    /// Required published impact on the LSR layer only.
    lsr_label: Option<emwin_service::LsrLabel>,
    /// Southern latitude.
    min_lat: Option<f64>,
    /// Northern latitude.
    max_lat: Option<f64>,
    /// Western longitude.
    min_lon: Option<f64>,
    /// Eastern longitude.
    max_lon: Option<f64>,
    /// Warning or watch cutoff.
    active_at: Option<DateTime<Utc>>,
    /// Forecast instant, independent of the latest known issuance (end). Replaces start.
    valid_at: Option<DateTime<Utc>>,
    /// Exclusive bulletin start.
    start: Option<DateTime<Utc>>,
    /// Inclusive cutoff.
    end: Option<DateTime<Utc>>,
    /// Maximum result count.
    limit: Option<i32>,
}

/// Map active warnings and watches or recent reports, discussions and outlooks.
#[utoipa::path(get,path="/v1/situation/layers/{layer}",tag="situation",
    params(("layer"=SituationLayer,Path,description="Map layer"),LayerParams),
    security(("bearer_auth"=[])),
    responses(
        (status=200,description="Map active warnings and watches or recent reports, discussions and outlooks.",body=SituationCollection),
        (status=400,description="Invalid situation request.",body=String),
        (status=401,description="Missing or invalid bearer token.",body=String),
        (status=503,description="Archive metadata persistence is not configured.",body=String)
    )
)]
pub(super) async fn situation_layer_handler(
    State(state): State<Arc<AppState>>,
    Path(layer): Path<SituationLayer>,
    Query(q): Query<LayerParams>,
) -> Result<Json<SituationCollection>, (StatusCode, String)> {
    // Validate all four edges as one geographic extent.
    let bounds = SituationBounds::parse(q.min_lon, q.min_lat, q.max_lon, q.max_lat)
        .map_err(map_archive_error)?;
    // Use one request time for default selectors and the collection timestamp.
    let now = Utc::now();
    // Separate as-of snapshots from rolling bulletin intervals.
    if q.start.is_some() && q.valid_at.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Use either start or valid_at.".to_owned(),
        ));
    }
    let query = SituationLayerQuery::new(layer, now, q.active_at, q.start, q.end, bounds, q.limit)
        .and_then(|query| query.with_valid_at(q.valid_at))
        .and_then(|query| query.with_lsr_label(q.lsr_label))
        .map_err(map_archive_error)?;
    // Project stored geometry without reloading full products.
    let features = archive_service(&state)?
        .list_situation_layer(query)
        .await
        .map_err(map_archive_error)?
        .into_iter()
        .map(|row| {
            // Give every feature product drill-down links.
            let mut properties = json!({
                "product_id": row.product_id,
                "detail_url": archive_product_url(row.product_id),
                "raw_url": archive_product_raw_url(row.product_id),
                "title": row.title,
                "office": row.office,
                "family": row.family,
                "source_timestamp_utc": row.source_timestamp_utc,
                "issue_count": row.issue_count,
                "vtec_count": row.vtec_count,
                "weather": row.weather,
            });
            if let Some(key) = row.incident {
                // The incident feature ID is the complete year-qualified route suffix.
                let url = format!("{}/incidents/{}", super::super::types::API_PREFIX, row.id);
                properties["incident_url"] = json!(url);
                properties["incident_products_url"] = json!(format!("{url}/products"));
                properties["incident"] = json!(key);
            }
            GeoJsonFeature::new(row.id, row.geometry, properties)
        })
        .collect();
    Ok(Json(SituationCollection {
        kind: "FeatureCollection",
        layer: Some(layer),
        generated_at: now,
        features,
    }))
}

/// Accepted parameters for the hotspots request.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
#[serde(deny_unknown_fields)]
pub(super) struct HotspotsParams {
    /// Southern latitude.
    min_lat: Option<f64>,
    /// Northern latitude.
    max_lat: Option<f64>,
    /// Western longitude.
    min_lon: Option<f64>,
    /// Eastern longitude.
    max_lon: Option<f64>,
    /// Geohash length from 2 to 6.
    precision: Option<i32>,
    /// Inclusive cutoff.
    end: Option<DateTime<Utc>>,
    /// Positive window in minutes.
    window_minutes: Option<i64>,
    /// Maximum result count.
    limit: Option<i32>,
}

/// Rank cells that intersect the requested bounding box.
#[utoipa::path(get,path="/v1/situation/hotspots",tag="situation",
    params(HotspotsParams),
    security(("bearer_auth"=[])),
    responses(
        (status=200,description="Rank cells that intersect the requested bounding box.",body=SituationCollection),
        (status=400,description="Invalid situation request.",body=String),
        (status=401,description="Missing or invalid bearer token.",body=String),
        (status=503,description="Archive metadata persistence is not configured.",body=String)
    )
)]
pub(super) async fn situation_hotspots_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HotspotsParams>,
) -> Result<Json<SituationCollection>, (StatusCode, String)> {
    // Validate all four edges as one geographic extent.
    let bounds = SituationBounds::parse(q.min_lon, q.min_lat, q.max_lon, q.max_lat)
        .map_err(map_archive_error)?;
    // Anchor the rolling interval to this request unless an end was supplied.
    let now = Utc::now();
    // Require a bounded viewport before starting spatial traversal.
    let query = SituationHotspotsQuery::new(
        bounds,
        q.precision,
        q.end.unwrap_or(now),
        q.window_minutes,
        q.limit,
    )
    .map_err(map_archive_error)?;
    // Serialize counts separately from the cell polygon.
    let features = archive_service(&state)?
        .list_situation_hotspots(query)
        .await
        .map_err(map_archive_error)?
        .into_iter()
        .map(|row| {
            // Geometry belongs to the feature, not its properties.
            let properties = json!(row);
            GeoJsonFeature::new(row.cell, row.geometry, properties)
        })
        .collect();
    Ok(Json(SituationCollection {
        kind: "FeatureCollection",
        layer: None,
        generated_at: now,
        features,
    }))
}

/// Accepted parameters for the summary request.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in=Query)]
#[serde(deny_unknown_fields)]
pub(super) struct SummaryParams {
    /// Southern latitude.
    min_lat: Option<f64>,
    /// Northern latitude.
    max_lat: Option<f64>,
    /// Western longitude.
    min_lon: Option<f64>,
    /// Eastern longitude.
    max_lon: Option<f64>,
    /// Issuing office.
    office: Option<String>,
    /// UGC state code.
    state: Option<String>,
    /// Inclusive cutoff.
    end: Option<DateTime<Utc>>,
    /// Positive window in minutes.
    window_minutes: Option<i64>,
    /// Ranked entries per list from 1 to 10.
    top_n: Option<i32>,
}

/// Count active incidents and recent activity in the selected region.
#[utoipa::path(get,path="/v1/situation/summary",tag="situation",
    params(SummaryParams),
    security(("bearer_auth"=[])),
    responses(
        (status=200,description="Count active incidents and recent activity in the selected region.",body=SituationSummary),
        (status=400,description="Invalid situation request.",body=String),
        (status=401,description="Missing or invalid bearer token.",body=String),
        (status=503,description="Archive metadata persistence is not configured.",body=String)
    )
)]
pub(super) async fn situation_summary_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SummaryParams>,
) -> Result<Json<SituationSummary>, (StatusCode, String)> {
    // Validate all four edges as one geographic extent.
    let bounds = SituationBounds::parse(q.min_lon, q.min_lat, q.max_lon, q.max_lat)
        .map_err(map_archive_error)?;
    // Resolve filters before crossing the archive boundary.
    let query = SituationSummaryQuery::new(
        bounds,
        q.office,
        q.state,
        q.end.unwrap_or_else(Utc::now),
        q.window_minutes,
        q.top_n,
    )
    .map_err(map_archive_error)?;
    archive_service(&state)?
        .get_situation_summary(query)
        .await
        .map(Json)
        .map_err(map_archive_error)
}
