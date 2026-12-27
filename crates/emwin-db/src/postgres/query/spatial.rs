//! Spatial SQL predicate construction for archive queries.

use super::super::PersistResult;
use super::ProductListQuery;
use super::validation::{validate_bbox, validate_point_distance};
use sqlx::{Postgres, QueryBuilder};

/// Append the segment-scoped candidate rows that intersect a bounding box.
pub(super) fn append_bbox_candidate_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
) {
    builder.push(
        "SELECT product_id, segment_index FROM product_polygons WHERE ST_Intersects(product_polygons.polygon_geom, ",
    );
    push_envelope(builder, min_lat, max_lat, min_lon, max_lon);
    builder.push(
        ") UNION SELECT product_id, segment_index FROM product_time_mot_loc WHERE ST_Intersects(product_time_mot_loc.path_geom, ",
    );
    push_envelope(builder, min_lat, max_lat, min_lon, max_lon);
    builder.push(")");

    for table in [
        "product_ugc_areas",
        "product_hvtec",
        "product_search_points",
    ] {
        builder
            .push(" UNION SELECT ")
            .push(table)
            .push(".product_id, ")
            .push(table)
            .push(".segment_index FROM ")
            .push(table)
            .push(" WHERE ");
        if table != "product_search_points" {
            builder.push(table).push(".point_geom IS NOT NULL AND ");
        }
        builder.push("ST_Covers(");
        push_envelope(builder, min_lat, max_lat, min_lon, max_lon);
        builder.push(", ").push(table).push(".point_geom)");
    }
}

/// Append the segment-scoped candidate rows inside or near a query point.
pub(super) fn append_distance_candidate_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    lat: f64,
    lon: f64,
    distance_meters: f64,
) {
    builder.push(
        "SELECT product_id, segment_index FROM product_polygons WHERE ST_Covers(product_polygons.polygon_geom, ",
    );
    push_point(builder, lat, lon);
    builder.push(
        ") UNION SELECT product_id, segment_index FROM product_time_mot_loc WHERE ST_DWithin(product_time_mot_loc.path_geom::geography, ",
    );
    push_point(builder, lat, lon);
    builder
        .push("::geography, ")
        .push_bind(distance_meters)
        .push(", false)");

    for table in [
        "product_ugc_areas",
        "product_hvtec",
        "product_search_points",
    ] {
        builder
            .push(" UNION SELECT ")
            .push(table)
            .push(".product_id, ")
            .push(table)
            .push(".segment_index FROM ")
            .push(table)
            .push(" WHERE ");
        if table != "product_search_points" {
            builder.push(table).push(".point_geom IS NOT NULL AND ");
        }
        builder
            .push("ST_DWithin(")
            .push(table)
            .push(".point_geom::geography, ");
        push_point(builder, lat, lon);
        builder
            .push("::geography, ")
            .push_bind(distance_meters)
            .push(", false)");
    }
}

/// Require one point geometry to satisfy every active spatial predicate.
pub(super) fn append_point_spatial_conditions(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    point_expr: &str,
) -> PersistResult<()> {
    if let Some((min_lat, max_lat, min_lon, max_lon)) = validate_bbox(query)? {
        builder.push(" AND ST_Covers(");
        push_envelope(builder, min_lat, max_lat, min_lon, max_lon);
        builder.push(", ").push(point_expr).push(")");
    }
    if let Some((lat, lon, distance_meters)) = validate_point_distance(query)? {
        builder
            .push(" AND ST_DWithin(")
            .push(point_expr)
            .push("::geography, ");
        push_point(builder, lat, lon);
        builder
            .push("::geography, ")
            .push_bind(distance_meters)
            .push(", false)");
    }
    Ok(())
}

/// Restrict returned feature rows to geometries that meet the spatial filter.
pub(super) fn append_feature_spatial_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
) -> PersistResult<()> {
    if let Some((min_lat, max_lat, min_lon, max_lon)) = validate_bbox(query)? {
        builder.push(" AND ST_Intersects(features.feature_geom, ");
        push_envelope(builder, min_lat, max_lat, min_lon, max_lon);
        builder.push(")");
    }

    if let Some((lat, lon, distance_meters)) = validate_point_distance(query)? {
        builder
            .push(" AND ((features.feature_kind = 'polygon' AND ST_Covers(features.feature_geom, ");
        push_point(builder, lat, lon);
        builder.push(
            ")) OR (features.feature_kind <> 'polygon' AND ST_DWithin(features.feature_geom::geography, ",
        );
        push_point(builder, lat, lon);
        builder
            .push("::geography, ")
            .push_bind(distance_meters)
            .push(", false)))");
    }

    Ok(())
}

/// Bind a WGS84 envelope for polygon, path and point candidates.
fn push_envelope(
    builder: &mut QueryBuilder<'_, Postgres>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
) {
    builder
        .push("ST_MakeEnvelope(")
        .push_bind(min_lon)
        .push(", ")
        .push_bind(min_lat)
        .push(", ")
        .push_bind(max_lon)
        .push(", ")
        .push_bind(max_lat)
        .push(", 4326)");
}

/// Bind a WGS84 point geometry in longitude/latitude order.
fn push_point(builder: &mut QueryBuilder<'_, Postgres>, lat: f64, lon: f64) {
    builder
        .push("ST_SetSRID(ST_MakePoint(")
        .push_bind(lon)
        .push(", ")
        .push_bind(lat)
        .push("), 4326)");
}
