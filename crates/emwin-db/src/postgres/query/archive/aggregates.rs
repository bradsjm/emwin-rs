//! Aggregate archive queries for facets, timeseries, and cells.

use super::super::filters::{
    append_facet_non_null_filter, append_feature_scope_filter, append_issue_alias_filters,
    append_product_filters, append_row_segment_scope, append_segment_cte,
    append_vtec_alias_filters,
};
use super::super::mappers::{
    cell_aggregate_bucket_from_row, facet_aggregate_bucket_from_row,
    timeseries_aggregate_bucket_from_row,
};
use super::super::spatial::append_feature_spatial_filter;
use super::super::sql::{
    archived_feature_source_sql, facet_aggregate_select_sql, geohash_alphabet_sql,
};
use crate::error::{PersistError, PersistResult};
use emwin_service::{
    AggregateCompleteness, CellAggregateQuery, CellAggregateResult, CellMeasure,
    FacetAggregateQuery, FacetAggregateResult, FacetDimension, TimeseriesAggregateQuery,
    TimeseriesAggregateResult, TimeseriesMeasure,
};
use sqlx::{PgPool, Postgres, QueryBuilder};

pub(crate) async fn list_facet_aggregate_query(
    pool: &PgPool,
    query: FacetAggregateQuery,
) -> PersistResult<FacetAggregateResult> {
    let limit = query.limit.clamp(1, 100);
    let mut builder = QueryBuilder::<Postgres>::new("");
    // VTEC facet rows are only counted from the matching product segments.
    let segmented = append_segment_cte(&mut builder, &query.filters)?;
    builder
        .push(" ")
        .push(facet_aggregate_select_sql(query.dimension));
    builder.push(" WHERE 1 = 1");
    append_product_filters(&mut builder, &query.filters)?;
    match query.dimension {
        FacetDimension::Phenomena | FacetDimension::Significance => {
            append_vtec_alias_filters(&mut builder, "facet", &query.filters)?;
            if segmented {
                append_row_segment_scope(&mut builder, "facet.segment_index");
            }
        }
        FacetDimension::Status => {
            append_vtec_alias_filters(&mut builder, "product_vtec", &query.filters)?;
            if segmented {
                append_row_segment_scope(&mut builder, "product_vtec.segment_index");
            }
        }
        FacetDimension::IssueKind | FacetDimension::IssueCode => {
            append_issue_alias_filters(&mut builder, "facet", &query.filters)
        }
        FacetDimension::Office | FacetDimension::Family | FacetDimension::ArtifactKind => {}
    }
    append_facet_non_null_filter(&mut builder, query.dimension);
    builder.push(" GROUP BY value ORDER BY count DESC, value ASC LIMIT ");
    builder.push_bind(i64::try_from(limit).expect("limit should fit in i64"));
    let items = builder
        .build()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| facet_aggregate_bucket_from_row(&row))
                .collect::<Vec<_>>()
        })
        .map_err(PersistError::from)?;
    Ok(FacetAggregateResult {
        completeness: AggregateCompleteness::exact(),
        items,
    })
}

/// Count matching rows in half-open UTC buckets, including empty buckets.
pub(crate) async fn list_timeseries_aggregate_query(
    pool: &PgPool,
    query: TimeseriesAggregateQuery,
) -> PersistResult<TimeseriesAggregateResult> {
    if query.end <= query.start {
        return Err(PersistError::InvalidRequest(
            "end must be after start".to_string(),
        ));
    }

    // A partial final bucket also counts toward the response limit.
    if query.end - query.start > query.bucket.duration() * 1_000 {
        return Err(PersistError::InvalidRequest(
            "timeseries request would produce more than 1000 buckets".to_string(),
        ));
    }

    let mut builder = QueryBuilder::<Postgres>::new("");
    // Incident joins count only rows from the matching product segments.
    let segmented = append_segment_cte(&mut builder, &query.filters)?;
    if segmented {
        builder.push(", matching_products AS (");
    } else {
        builder.push("WITH matching_products AS (");
    }
    builder.push(
        "
            SELECT
                products.id,
                products.source_timestamp_utc
            FROM products
            WHERE 1 = 1",
    );
    append_product_filters(&mut builder, &query.filters)?;
    builder.push("), buckets AS (SELECT bucket_start, LEAST(bucket_start + interval '");
    builder
        .push(query.bucket.postgres_interval())
        .push("', ")
        .push_bind(query.end)
        .push(") AS bucket_end FROM generate_series(")
        .push_bind(query.start)
        .push(", ")
        .push_bind(query.end)
        .push(", interval '")
        .push(query.bucket.postgres_interval())
        .push("') AS bucket_start WHERE bucket_start < ")
        .push_bind(query.end)
        .push(") SELECT buckets.bucket_start, buckets.bucket_end, ");
    // Count only actual child rows, not the all-null tuple in empty buckets.
    builder.push(match query.measure {
        TimeseriesMeasure::ProductCount => "COUNT(matching_products.id)",
        TimeseriesMeasure::IssueCount => "COUNT(product_issues.id)",
        TimeseriesMeasure::IncidentCount => "COUNT(DISTINCT (product_vtec.office, product_vtec.phenomena, product_vtec.significance, product_vtec.etn, history.event_year)) FILTER (WHERE history.product_id IS NOT NULL)",
    });
    // Round both half-open bounds up to whole seconds so the timestamp index remains usable.
    builder.push(" AS count FROM buckets LEFT JOIN matching_products
        ON matching_products.source_timestamp_utc >= CEIL(EXTRACT(EPOCH FROM buckets.bucket_start))::bigint
        AND matching_products.source_timestamp_utc < CEIL(EXTRACT(EPOCH FROM buckets.bucket_end))::bigint");
    match query.measure {
        TimeseriesMeasure::ProductCount => {}
        TimeseriesMeasure::IssueCount => {
            builder.push(
                " LEFT JOIN product_issues ON product_issues.product_id = matching_products.id",
            );
            append_issue_alias_filters(&mut builder, "product_issues", &query.filters);
        }
        TimeseriesMeasure::IncidentCount => {
            builder
                .push(" LEFT JOIN product_vtec ON product_vtec.product_id = matching_products.id AND product_vtec.status = 'O'");
            append_vtec_alias_filters(&mut builder, "product_vtec", &query.filters)?;
            if segmented {
                builder.push(
                    " AND EXISTS (SELECT 1 FROM matching_segments WHERE matching_segments.product_id = matching_products.id AND matching_segments.segment_index IS NOT DISTINCT FROM product_vtec.segment_index)",
                );
            }
            builder.push(" LEFT JOIN incident_history history ON (history.product_id, history.office, history.phenomena, history.significance, history.etn) = (product_vtec.product_id, product_vtec.office, product_vtec.phenomena, product_vtec.significance, product_vtec.etn)");
        }
    }
    builder.push(
        " GROUP BY buckets.bucket_start, buckets.bucket_end ORDER BY buckets.bucket_start ASC",
    );

    let items = builder
        .build()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| timeseries_aggregate_bucket_from_row(&row))
                .collect::<Vec<_>>()
        })
        .map_err(PersistError::from)?;
    Ok(TimeseriesAggregateResult {
        completeness: AggregateCompleteness::exact(),
        items,
    })
}

/// Count each product once per cell intersected by its matching geometries.
pub(crate) async fn list_cell_aggregate_query(
    pool: &PgPool,
    query: CellAggregateQuery,
) -> PersistResult<CellAggregateResult> {
    if query.measure != CellMeasure::ProductCount {
        return Err(PersistError::InvalidRequest(
            "unsupported cell aggregate measure".to_string(),
        ));
    }
    if !(1..=6).contains(&query.precision) {
        return Err(PersistError::InvalidRequest(
            "precision must be between 1 and 6".to_string(),
        ));
    }

    let limit = query.limit.clamp(1, 1000);
    let precision = i32::from(query.precision);
    let mut builder = QueryBuilder::<Postgres>::new("");
    // Cell counts include only features from the matching product segments.
    let segmented = append_segment_cte(&mut builder, &query.filters)?;
    if segmented {
        builder.push(", matching_features AS (");
    } else {
        builder.push("WITH matching_features AS (");
    }
    builder.push(
        "
            SELECT DISTINCT
                features.product_id,
                features.feature_geom",
    );
    builder.push(archived_feature_source_sql());
    builder.push(" WHERE 1 = 1");
    append_product_filters(&mut builder, &query.filters)?;
    append_feature_spatial_filter(&mut builder, &query.filters)?;
    append_feature_scope_filter(&mut builder, &query.filters, segmented);
    // Descend the geohash tree once per feature. A global tree would rescan every
    // geometry for each prefix, then repeat those intersections to count products.
    builder.push(
        ") SELECT cell, COUNT(DISTINCT product_id) AS count
        FROM matching_features
        CROSS JOIN LATERAL (
            WITH RECURSIVE prefixes(cell) AS (
                VALUES (''::text)
                UNION ALL
                SELECT cell || chars.ch
                FROM prefixes CROSS JOIN ",
    );
    builder.push(geohash_alphabet_sql());
    builder.push(" AS chars(ch) WHERE char_length(cell) < ");
    builder.push_bind(precision);
    builder.push(
        " AND ST_Intersects(
                    feature_geom, ST_SetSRID(ST_GeomFromGeoHash(cell || chars.ch), 4326)
                )
            ) SELECT cell FROM prefixes WHERE char_length(cell) = ",
    );
    builder.push_bind(precision);
    builder
        .push(") AS hits GROUP BY cell ORDER BY count DESC, cell ASC LIMIT ")
        .push_bind(i64::try_from(limit).expect("limit should fit in i64"));

    let items = builder
        .build()
        .fetch_all(pool)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| cell_aggregate_bucket_from_row(&row))
                .collect::<Vec<_>>()
        })
        .map_err(PersistError::from)?;
    Ok(CellAggregateResult {
        completeness: AggregateCompleteness::exact(),
        items,
    })
}
