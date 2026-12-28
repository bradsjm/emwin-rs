//! Non-spatial SQL predicate construction for archive queries.

use super::super::PersistResult;
use super::spatial::{
    append_bbox_candidate_set, append_distance_candidate_set, append_point_spatial_conditions,
};
use super::validation::{map_service_error, validate_bbox, validate_point_distance};
use super::{
    FacetDimension, ProductListQuery, normalize_lower, normalize_upper, split_csv_i64,
    split_csv_values,
};
use sqlx::{Postgres, QueryBuilder};

/// Wind observation kinds whose canonical lower bound is measured in mph.
const WIND_KINDS: [&str; 2] = ["legacy_wind", "max_wind_gust"];
/// Hail observation kinds whose canonical lower bound is measured in inches.
const HAIL_KINDS: [&str; 2] = ["legacy_hail", "max_hail_size"];

macro_rules! text_filter {
    ($builder:expr, $query:expr, $field:ident, $column:literal, $normalize:expr) => {
        append_text_set_filter($builder, $column, $query.$field.as_deref(), $normalize);
    };
}

macro_rules! bool_filter {
    ($builder:expr, $query:expr, $field:ident, $column:literal) => {
        append_bool_filter($builder, $column, $query.$field);
    };
}

/// True when the query has a positive predicate that needs one matching segment.
pub(super) fn has_segment_filters(query: &ProductListQuery) -> bool {
    has_csv_filter(query.state.as_deref())
        || has_csv_filter(query.county.as_deref())
        || has_csv_filter(query.zone.as_deref())
        || has_csv_filter(query.fire_zone.as_deref())
        || has_csv_filter(query.marine_zone.as_deref())
        || has_vtec_criteria(query)
        || has_csv_filter(query.transmission.as_deref())
        || has_hvtec_criteria(query)
        || has_csv_filter(query.wind_hail_kind.as_deref())
        || query.min_wind_mph.is_some()
        || query.min_hail_inches.is_some()
        || has_spatial_inputs(query)
        || has_positive_presence(query)
}

/// Prepend the set of product/segment pairs that satisfy every positive predicate.
///
/// Each predicate contributes a set of `(product_id, segment_index)` pairs. Intersecting
/// the sets keeps all predicates on one segment; PostgreSQL treats NULL segment indices
/// as equal for INTERSECT, so generic bodies and LSR reports share their NULL segment.
pub(super) fn append_segment_cte(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
) -> PersistResult<bool> {
    query.validate().map_err(map_service_error)?;
    if !has_segment_filters(query) {
        return Ok(false);
    }

    builder.push("WITH matching_segments AS (");
    // Track whether an INTERSECT separator is needed before the next predicate set.
    let mut first = true;
    append_ugc_segment_sets(builder, query, &mut first)?;
    append_vtec_segment_set(builder, query, &mut first)?;
    append_hvtec_segment_set(builder, query, &mut first);
    append_wind_hail_segment_sets(builder, query, &mut first);
    append_spatial_segment_sets(builder, query, &mut first)?;
    append_presence_segment_sets(builder, query, &mut first);
    debug_assert!(
        !first,
        "segment filters must add at least one predicate set"
    );
    builder.push(")");
    Ok(true)
}

/// Append the product-wide archive filters and require a matching segment when scoped.
pub(super) fn append_product_filters(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
) -> PersistResult<()> {
    query.validate().map_err(map_service_error)?;
    append_like_filter(builder, "products.filename", query.filename.as_deref());
    text_filter!(
        builder,
        query,
        source_receiver,
        "products.source_receiver",
        normalize_lower
    );
    text_filter!(builder, query, source, "products.source", normalize_lower);
    text_filter!(builder, query, pil, "products.pil", normalize_upper);
    text_filter!(builder, query, family, "products.family", normalize_lower);
    text_filter!(
        builder,
        query,
        artifact_kind,
        "products.artifact_kind",
        normalize_lower
    );
    text_filter!(
        builder,
        query,
        container,
        "products.container",
        normalize_lower
    );
    text_filter!(
        builder,
        query,
        wmo_prefix,
        "products.wmo_prefix",
        normalize_upper
    );
    text_filter!(
        builder,
        query,
        office,
        "products.office_code",
        normalize_upper
    );
    append_case_insensitive_text_set_filter(
        builder,
        "products.office_city",
        query.office_city.as_deref(),
    );
    text_filter!(
        builder,
        query,
        office_state,
        "products.office_state",
        normalize_upper
    );
    text_filter!(
        builder,
        query,
        bbb_kind,
        "products.bbb_kind",
        normalize_lower
    );
    text_filter!(builder, query, cccc, "products.cccc", normalize_upper);
    text_filter!(builder, query, ttaaii, "products.ttaaii", normalize_upper);
    text_filter!(builder, query, afos, "products.afos", normalize_upper);
    text_filter!(builder, query, bbb, "products.bbb", normalize_upper);
    bool_filter!(builder, query, has_issues, "products.has_issues");
    // Negative body presence is product-wide; positive presence is in the segment CTE.
    append_negative_presence_filter(builder, query.has_vtec, "products.has_vtec");
    append_negative_presence_filter(builder, query.has_ugc, "products.has_ugc");
    append_negative_presence_filter(builder, query.has_hvtec, "products.has_hvtec");
    append_negative_presence_filter(builder, query.has_latlon, "products.has_latlon");
    append_negative_presence_filter(builder, query.has_time_mot_loc, "products.has_time_mot_loc");
    append_negative_presence_filter(builder, query.has_wind_hail, "products.has_wind_hail");

    if let Some(after) = query.source_timestamp_after {
        builder
            .push(" AND products.source_timestamp_utc >= ")
            .push_bind(after);
    }
    if let Some(before) = query.source_timestamp_before {
        builder
            .push(" AND products.source_timestamp_utc <= ")
            .push_bind(before);
    }
    if let Some(after) = query.ingested_after {
        builder
            .push(" AND products.ingested_at >= ")
            .push_bind(after);
    }
    if let Some(before) = query.ingested_before {
        builder
            .push(" AND products.ingested_at <= ")
            .push_bind(before);
    }

    if query.issue_kind.is_some() || query.issue_code.is_some() {
        builder.push(
            " AND EXISTS (SELECT 1 FROM product_issues WHERE product_issues.product_id = products.id",
        );
        append_issue_alias_filters(builder, "product_issues", query);
        builder.push(")");
    }

    if has_segment_filters(query) {
        builder.push(
            " AND EXISTS (SELECT 1 FROM matching_segments WHERE matching_segments.product_id = products.id)",
        );
    }

    // Spatial validation checks the full query, including the signed byte limits.
    if let Some(min_size) = query.min_size {
        builder
            .push(" AND products.size_bytes >= ")
            .push_bind(min_size as i64);
    }
    if let Some(max_size) = query.max_size {
        builder
            .push(" AND products.size_bytes <= ")
            .push_bind(max_size as i64);
    }
    Ok(())
}

pub(super) fn append_issue_alias_filters(
    builder: &mut QueryBuilder<'_, Postgres>,
    alias: &str,
    query: &ProductListQuery,
) {
    if let Some(kinds) = split_csv_values(query.issue_kind.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.kind"), kinds);
    }
    if let Some(codes) = split_csv_values(query.issue_code.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.code"), codes);
    }
}

/// Append the VTEC criteria and transmission filter to one VTEC code row.
pub(super) fn append_vtec_alias_filters(
    builder: &mut QueryBuilder<'_, Postgres>,
    alias: &str,
    query: &ProductListQuery,
) -> PersistResult<()> {
    if let Some(values) = split_csv_values(query.vtec_phenomena.as_deref(), normalize_upper) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.phenomena"), values);
    }
    if let Some(values) = split_csv_values(query.vtec_significance.as_deref(), normalize_upper) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.significance"), values);
    }
    if let Some(values) = split_csv_values(query.vtec_action.as_deref(), normalize_upper) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.action"), values);
    }
    if let Some(values) = split_csv_values(query.vtec_office.as_deref(), normalize_upper) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.office"), values);
    }
    if let Some(values) = split_csv_i64(query.etn.as_deref())? {
        builder.push(" AND ");
        append_in_clause_i64(builder, &format!("{alias}.etn"), values);
    }
    if let Some(values) = split_csv_values(query.transmission.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.transmission"), values);
    }
    Ok(())
}

/// Restrict feature rows to matching segments and LSR report states.
pub(super) fn append_feature_scope_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    segmented: bool,
) {
    if segmented {
        builder.push(
            " AND EXISTS (SELECT 1 FROM matching_segments WHERE matching_segments.product_id = features.product_id AND matching_segments.segment_index IS NOT DISTINCT FROM features.segment_index)",
        );
    }
    if let Some(states) = split_csv_values(query.state.as_deref(), normalize_upper) {
        builder.push(
            " AND (features.feature_kind <> 'search_point' OR features.source_kind IS DISTINCT FROM 'lsr' OR ",
        );
        append_in_clause(builder, "features.report_state", states);
        builder.push(")");
    }
}

/// Restrict a facet join row to the matching segments of its product.
pub(super) fn append_row_segment_scope(
    builder: &mut QueryBuilder<'_, Postgres>,
    segment_expr: &str,
) {
    builder
        .push(" AND EXISTS (SELECT 1 FROM matching_segments WHERE matching_segments.product_id = products.id AND matching_segments.segment_index IS NOT DISTINCT FROM ")
        .push(segment_expr)
        .push(")");
}

pub(super) fn append_facet_non_null_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    dimension: FacetDimension,
) {
    match dimension {
        FacetDimension::Office => builder.push(" AND products.office_code IS NOT NULL"),
        FacetDimension::Family => builder.push(" AND products.family IS NOT NULL"),
        FacetDimension::ArtifactKind => builder.push(" AND products.artifact_kind IS NOT NULL"),
        FacetDimension::Phenomena => builder.push(" AND facet.phenomena IS NOT NULL"),
        FacetDimension::Significance => builder.push(" AND facet.significance IS NOT NULL"),
        FacetDimension::Status => builder.push(" AND facet.current_status IS NOT NULL"),
        FacetDimension::IssueKind => builder.push(" AND facet.kind IS NOT NULL"),
        FacetDimension::IssueCode => builder.push(" AND facet.code IS NOT NULL"),
    };
}

/// Build the UGC state/kind sets whose areas belong to one segment.
fn append_ugc_segment_sets(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) -> PersistResult<()> {
    let state_values = split_csv_values(query.state.as_deref(), normalize_upper);
    let mut has_kind_filter = false;
    for (kind, raw_values) in [
        ("county", query.county.as_deref()),
        ("zone", query.zone.as_deref()),
        ("fire_zone", query.fire_zone.as_deref()),
        ("marine_zone", query.marine_zone.as_deref()),
    ] {
        let Some(values) = split_csv_values(raw_values, normalize_upper) else {
            continue;
        };
        has_kind_filter = true;
        begin_intersect_set(builder, first);
        builder
            .push("SELECT product_id, segment_index FROM product_ugc_areas WHERE area_kind = ")
            .push_bind(kind.to_string())
            .push(" AND ");
        append_in_clause(builder, "ugc_code", values);
        if let Some(states) = &state_values {
            builder.push(" AND ");
            append_in_clause(builder, "state", states.clone());
        }
        end_intersect_set(builder);
    }
    if let Some(states) = &state_values
        && !has_kind_filter
    {
        begin_intersect_set(builder, first);
        builder.push("SELECT product_id, segment_index FROM product_ugc_areas WHERE area_kind <> 'dispatch' AND ");
        append_in_clause(builder, "state", states.clone());
        builder.push(
            " UNION SELECT product_id, segment_index FROM product_search_points WHERE source_kind = 'lsr' AND ",
        );
        append_in_clause(builder, "report_state", states.clone());
        append_point_spatial_conditions(builder, query, "product_search_points.point_geom")?;
        end_intersect_set(builder);
    }
    Ok(())
}

/// Build the VTEC criteria set plus the non-VTEC transmission fallback.
fn append_vtec_segment_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) -> PersistResult<()> {
    let has_criteria = has_vtec_criteria(query);
    let transmission = split_csv_values(query.transmission.as_deref(), normalize_lower);
    if has_criteria {
        begin_intersect_set(builder, first);
        builder.push("SELECT product_id, segment_index FROM product_vtec WHERE TRUE");
        append_vtec_alias_filters(builder, "product_vtec", query)?;
        end_intersect_set(builder);
    } else if let Some(transmission) = transmission {
        begin_intersect_set(builder, first);
        builder.push("SELECT product_id, segment_index FROM product_vtec WHERE TRUE");
        append_vtec_alias_filters(builder, "product_vtec", query)?;
        builder.push(
            " UNION SELECT p.id AS product_id, NULL::integer AS segment_index FROM products p WHERE p.has_vtec = FALSE AND ",
        );
        append_in_clause(builder, "p.transmission", transmission);
        end_intersect_set(builder);
    }
    Ok(())
}

/// Build the single-code HVTEC criteria set.
fn append_hvtec_segment_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) {
    if !has_hvtec_criteria(query) {
        return;
    }
    begin_intersect_set(builder, first);
    builder.push("SELECT product_id, segment_index FROM product_hvtec WHERE TRUE");
    append_hvtec_alias_filters(builder, "product_hvtec", query);
    end_intersect_set(builder);
}

/// Build separate wind, hail and requested-kind wind/hail sets on one segment.
fn append_wind_hail_segment_sets(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) {
    let requested = split_csv_values(query.wind_hail_kind.as_deref(), normalize_lower);
    if let Some(kinds) = &requested {
        begin_intersect_set(builder, first);
        builder.push("SELECT product_id, segment_index FROM product_wind_hail WHERE ");
        append_in_clause(builder, "kind", kinds.clone());
        end_intersect_set(builder);
    }
    if let Some(min_wind) = query.min_wind_mph {
        begin_intersect_set(builder, first);
        append_threshold_observation_set(
            builder,
            threshold_kinds(requested.as_deref(), &WIND_KINDS),
            min_wind,
        );
        end_intersect_set(builder);
    }
    if let Some(min_hail) = query.min_hail_inches {
        begin_intersect_set(builder, first);
        append_threshold_observation_set(
            builder,
            threshold_kinds(requested.as_deref(), &HAIL_KINDS),
            min_hail,
        );
        end_intersect_set(builder);
    }
}

/// Build the spatial candidate sets for bbox and point-radius filters.
fn append_spatial_segment_sets(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) -> PersistResult<()> {
    if let Some((min_lat, max_lat, min_lon, max_lon)) = validate_bbox(query)? {
        begin_intersect_set(builder, first);
        append_bbox_candidate_set(builder, min_lat, max_lat, min_lon, max_lon);
        end_intersect_set(builder);
    }
    if let Some((lat, lon, distance_meters)) = validate_point_distance(query)? {
        begin_intersect_set(builder, first);
        append_distance_candidate_set(builder, lat, lon, distance_meters);
        end_intersect_set(builder);
    }
    Ok(())
}

/// Build positive body-presence sets tied to the matching segment.
fn append_presence_segment_sets(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &ProductListQuery,
    first: &mut bool,
) {
    if query.has_vtec == Some(true) {
        append_table_presence_set(builder, first, "product_vtec");
    }
    if query.has_ugc == Some(true) {
        append_table_presence_set(builder, first, "product_ugc_areas");
    }
    if query.has_hvtec == Some(true) {
        append_table_presence_set(builder, first, "product_hvtec");
    }
    if query.has_latlon == Some(true) {
        append_table_presence_set(builder, first, "product_polygons");
    }
    if query.has_time_mot_loc == Some(true) {
        append_table_presence_set(builder, first, "product_time_mot_loc");
    }
    if query.has_wind_hail == Some(true) {
        append_table_presence_set(builder, first, "product_wind_hail");
    }
}

/// Build one set containing all segment indices present in a fact table.
fn append_table_presence_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    first: &mut bool,
    table: &'static str,
) {
    begin_intersect_set(builder, first);
    builder
        .push("SELECT product_id, segment_index FROM ")
        .push(table);
    end_intersect_set(builder);
}

/// Append the HVTEC criteria to one HVTEC code row.
fn append_hvtec_alias_filters(
    builder: &mut QueryBuilder<'_, Postgres>,
    alias: &str,
    query: &ProductListQuery,
) {
    if let Some(values) = split_csv_values(query.hvtec_nwslid.as_deref(), normalize_upper) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.nwslid"), values);
    }
    if let Some(values) = split_csv_values(query.hvtec_severity.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.severity"), values);
    }
    if let Some(values) = split_csv_values(query.hvtec_cause.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.cause"), values);
    }
    if let Some(values) = split_csv_values(query.hvtec_record.as_deref(), normalize_lower) {
        builder.push(" AND ");
        append_in_clause(builder, &format!("{alias}.record"), values);
    }
}

/// Intersect the category kinds with the requested wind/hail kinds.
fn threshold_kinds(requested: Option<&[String]>, defaults: &[&str]) -> Vec<String> {
    defaults
        .iter()
        .filter(|kind| requested.is_none_or(|values| values.iter().any(|value| value == *kind)))
        .map(|kind| (*kind).to_string())
        .collect()
}

/// Emit a threshold set on the canonical lower bound for allowed kinds.
fn append_threshold_observation_set(
    builder: &mut QueryBuilder<'_, Postgres>,
    kinds: Vec<String>,
    minimum: f64,
) {
    if kinds.is_empty() {
        builder
            .push("SELECT NULL::bigint AS product_id, NULL::integer AS segment_index WHERE FALSE");
        return;
    }
    builder.push("SELECT product_id, segment_index FROM product_wind_hail WHERE ");
    append_in_clause(builder, "kind", kinds);
    builder
        .push(" AND guaranteed_lower_bound >= ")
        .push_bind(minimum);
}

/// Start another parenthesized set in the matching-segment intersection.
fn begin_intersect_set(builder: &mut QueryBuilder<'_, Postgres>, first: &mut bool) {
    if *first {
        *first = false;
    } else {
        builder.push(" INTERSECT ");
    }
    builder.push("(");
}

/// Close one matching-segment intersection set.
fn end_intersect_set(builder: &mut QueryBuilder<'_, Postgres>) {
    builder.push(")");
}

/// True when a comma-delimited filter has at least one value.
fn has_csv_filter(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| value.split(',').any(|part| !part.trim().is_empty()))
}

/// True when any single-code VTEC criterion is requested.
fn has_vtec_criteria(query: &ProductListQuery) -> bool {
    has_csv_filter(query.vtec_phenomena.as_deref())
        || has_csv_filter(query.vtec_significance.as_deref())
        || has_csv_filter(query.vtec_action.as_deref())
        || has_csv_filter(query.vtec_office.as_deref())
        || has_csv_filter(query.etn.as_deref())
}

/// True when any single-code HVTEC criterion is requested.
fn has_hvtec_criteria(query: &ProductListQuery) -> bool {
    has_csv_filter(query.hvtec_nwslid.as_deref())
        || has_csv_filter(query.hvtec_severity.as_deref())
        || has_csv_filter(query.hvtec_cause.as_deref())
        || has_csv_filter(query.hvtec_record.as_deref())
}

/// True when any spatial filter input is present.
fn has_spatial_inputs(query: &ProductListQuery) -> bool {
    query.lat.is_some()
        || query.lon.is_some()
        || query.min_lat.is_some()
        || query.max_lat.is_some()
        || query.min_lon.is_some()
        || query.max_lon.is_some()
}

/// True when positive body presence must be scoped to a segment.
fn has_positive_presence(query: &ProductListQuery) -> bool {
    query.has_vtec == Some(true)
        || query.has_ugc == Some(true)
        || query.has_hvtec == Some(true)
        || query.has_latlon == Some(true)
        || query.has_time_mot_loc == Some(true)
        || query.has_wind_hail == Some(true)
}

/// Apply negative body presence product-wide rather than per segment.
fn append_negative_presence_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    value: Option<bool>,
    column: &str,
) {
    if value == Some(false) {
        builder.push(" AND ").push(column).push(" = FALSE");
    }
}

fn append_like_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    column: &str,
    raw_value: Option<&str>,
) {
    let Some(raw_value) = raw_value.map(str::trim).filter(|value| !value.is_empty()) else {
        return;
    };
    // Only '*' is a wildcard. Escape literal SQL pattern characters first.
    let pattern = raw_value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
        .replace('*', "%");
    builder
        .push(" AND ")
        .push(column)
        .push(" ILIKE ")
        .push_bind(pattern);
}

fn append_bool_filter(builder: &mut QueryBuilder<'_, Postgres>, column: &str, value: Option<bool>) {
    if let Some(value) = value {
        builder
            .push(" AND ")
            .push(column)
            .push(" = ")
            .push_bind(value);
    }
}

fn append_text_set_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    column: &str,
    raw_values: Option<&str>,
    normalize: fn(&str) -> String,
) {
    let Some(values) = split_csv_values(raw_values, normalize) else {
        return;
    };
    builder.push(" AND ");
    append_in_clause(builder, column, values);
}

fn append_case_insensitive_text_set_filter(
    builder: &mut QueryBuilder<'_, Postgres>,
    column: &str,
    raw_values: Option<&str>,
) {
    let Some(values) = split_csv_values(raw_values, normalize_lower) else {
        return;
    };
    builder.push(" AND LOWER(").push(column).push(") IN (");
    let mut separated = builder.separated(", ");
    for value in values {
        separated.push_bind(value);
    }
    separated.push_unseparated(")");
}

fn append_in_clause(builder: &mut QueryBuilder<'_, Postgres>, column: &str, values: Vec<String>) {
    builder.push(column).push(" IN (");
    let mut separated = builder.separated(", ");
    for value in values {
        separated.push_bind(value);
    }
    separated.push_unseparated(")");
}

fn append_in_clause_i64(builder: &mut QueryBuilder<'_, Postgres>, column: &str, values: Vec<i64>) {
    builder.push(column).push(" IN (");
    let mut separated = builder.separated(", ");
    for value in values {
        separated.push_bind(value);
    }
    separated.push_unseparated(")");
}

#[cfg(test)]
mod tests {
    use super::{
        append_feature_scope_filter, append_product_filters, append_segment_cte,
        has_segment_filters,
    };
    use crate::postgres::query::ProductListQuery;
    use crate::postgres::query::spatial::append_feature_spatial_filter;
    use sqlx::{Postgres, QueryBuilder};

    fn product_sql(query: &ProductListQuery) -> String {
        let mut builder = QueryBuilder::<Postgres>::new("");
        append_segment_cte(&mut builder, query).expect("segment CTE should build");
        builder.push(" SELECT 1 FROM products WHERE 1 = 1");
        append_product_filters(&mut builder, query).expect("product filters should build");
        builder.into_sql()
    }

    #[test]
    fn segment_scope_intersects_ugc_and_vtec_predicates() {
        let query = ProductListQuery {
            state: Some("PA".to_string()),
            county: Some("PAC061".to_string()),
            vtec_action: Some("CON".to_string()),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&query);
        assert!(sql.starts_with("WITH matching_segments AS ("));
        assert_eq!(sql.matches(" INTERSECT ").count(), 1);
        assert!(sql.contains("product_ugc_areas"));
        assert!(sql.contains("product_vtec.action IN ("));
        assert!(sql.contains("matching_segments.product_id = products.id"));

        let metadata_only = ProductListQuery {
            office: Some("KOAX".to_string()),
            ..ProductListQuery::default()
        };
        assert!(!has_segment_filters(&metadata_only));
        assert!(!product_sql(&metadata_only).contains("matching_segments"));
    }

    #[test]
    fn transmission_uses_vtec_rows_or_non_vtec_products() {
        let transmission_only = ProductListQuery {
            transmission: Some("TEST".to_string()),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&transmission_only);
        assert!(sql.contains("product_vtec.transmission IN ("));
        assert!(sql.contains("p.has_vtec = FALSE AND p.transmission IN ("));

        let with_criteria = ProductListQuery {
            transmission: Some("test".to_string()),
            vtec_phenomena: Some("SV".to_string()),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&with_criteria);
        assert!(sql.contains("product_vtec.phenomena IN ("));
        assert!(sql.contains("product_vtec.transmission IN ("));
        assert!(!sql.contains("p.has_vtec = FALSE"));
    }

    #[test]
    fn wind_hail_thresholds_use_canonical_bound_on_requested_kinds() {
        let query = ProductListQuery {
            wind_hail_kind: Some("max_wind_gust,max_hail_size".to_string()),
            min_wind_mph: Some(60.0),
            min_hail_inches: Some(1.0),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&query);
        assert!(sql.contains("guaranteed_lower_bound >="));
        assert!(!sql.contains("numeric_value"));
        assert_eq!(sql.matches("FROM product_wind_hail").count(), 3);
        assert_eq!(sql.matches(" INTERSECT ").count(), 2);

        let incompatible = ProductListQuery {
            wind_hail_kind: Some("legacy_hail".to_string()),
            min_wind_mph: Some(50.0),
            ..ProductListQuery::default()
        };
        assert!(product_sql(&incompatible).contains("WHERE FALSE"));
    }

    #[test]
    fn negative_presence_remains_product_wide() {
        let query = ProductListQuery {
            has_vtec: Some(false),
            has_wind_hail: Some(false),
            county: Some("PAC061".to_string()),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&query);
        assert!(sql.contains("products.has_vtec = FALSE"));
        assert!(sql.contains("products.has_wind_hail = FALSE"));
        assert!(!sql.contains("FROM product_vtec"));
        assert!(!sql.contains("FROM product_wind_hail"));
    }

    #[test]
    fn spatial_sets_use_covers_and_spheroid_false() {
        let query = ProductListQuery {
            lat: Some(41.5),
            lon: Some(-95.5),
            distance_miles: Some(5.0),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&query);
        assert!(sql.contains("ST_Covers(product_polygons.polygon_geom"));
        assert!(sql.matches(", false)").count() >= 4);

        let bbox = ProductListQuery {
            min_lat: Some(41.0),
            max_lat: Some(42.0),
            min_lon: Some(-97.0),
            max_lon: Some(-95.0),
            ..ProductListQuery::default()
        };
        let sql = product_sql(&bbox);
        assert!(sql.contains("ST_Intersects(product_polygons.polygon_geom"));
        assert!(sql.contains("ST_Covers(ST_MakeEnvelope("));
    }

    #[test]
    fn feature_scope_uses_matching_segment_and_lsr_state() {
        let query = ProductListQuery {
            state: Some("PA".to_string()),
            county: Some("PAC061".to_string()),
            ..ProductListQuery::default()
        };
        let mut builder = QueryBuilder::<Postgres>::new("");
        let segmented = append_segment_cte(&mut builder, &query).expect("CTE should build");
        builder.push(" SELECT 1 FROM features WHERE 1 = 1");
        append_feature_scope_filter(&mut builder, &query, segmented);
        let sql = builder.into_sql();
        assert!(sql.contains(
            "matching_segments.segment_index IS NOT DISTINCT FROM features.segment_index"
        ));
        assert!(sql.contains("features.report_state IN ("));
    }

    #[test]
    fn feature_spatial_filter_uses_spheroid_false_for_points() {
        let query = ProductListQuery {
            lat: Some(41.5),
            lon: Some(-95.5),
            distance_miles: Some(5.0),
            ..ProductListQuery::default()
        };
        let mut builder = QueryBuilder::<Postgres>::new("SELECT 1 FROM features WHERE 1 = 1");
        append_feature_spatial_filter(&mut builder, &query).expect("filter should build");
        let sql = builder.into_sql();
        assert!(sql.contains("features.feature_kind = 'polygon' AND ST_Covers"));
        assert!(sql.contains("features.feature_kind <> 'polygon' AND ST_DWithin"));
        assert!(sql.contains(", false)))"));
    }
}
