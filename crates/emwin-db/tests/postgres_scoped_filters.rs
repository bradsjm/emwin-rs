//! Archive filters must bind every positive predicate to one matching segment.
//! Cross-segment products such as SVSCTPPA (PAC013 CAN vs PAC061 CON) expose a leak when
//! county, action, thresholds or spatial filters match different rows. Existing query
//! tests use single-segment fixtures and cannot detect that leak.
mod common;

use common::*;
use emwin_db::{PostgresMetadataSink, build_completed_file_metadata};
use emwin_service::{self as service, FacetDimension, FeatureKind, SourceKind};

/// Real mixed-segment statement with PAC013 CAN in segment 0 and PAC061 CON in segment 1.
const SVSCTPPA: &str = include_str!(
    "../../emwin-parser/tests/fixtures/products/generic/severe_weather_statement/SVSCTPPA.TXT"
);

async fn product_ids(sink: &PostgresMetadataSink, query: service::ProductListQuery) -> Vec<i64> {
    sink.list_archived_products(query)
        .await
        .expect("product query should succeed")
        .items
        .into_iter()
        .map(|item| item.product_id)
        .collect()
}

#[tokio::test]
async fn svsctppa_requires_same_segment_for_county_action_and_presence() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    cleanup_rows(&sink, &["SVSCTPPA.TXT"], &[]).await;

    let product_id = persist_metadata(
        &sink,
        build_completed_file_metadata(
            "SVSCTPPA.TXT",
            1_773_262_080,
            SourceKind::Qbt,
            SVSCTPPA.as_bytes(),
        ),
    )
    .await;

    let query = |county: &str, action: &str| service::ProductListQuery {
        county: Some(county.to_string()),
        vtec_action: Some(action.to_string()),
        limit: 10,
        ..Default::default()
    };
    assert_eq!(
        product_ids(&sink, query("PAC061", "CON")).await,
        vec![product_id]
    );
    assert!(product_ids(&sink, query("PAC013", "CON")).await.is_empty());
    assert_eq!(
        product_ids(&sink, query("PAC013", "CAN")).await,
        vec![product_id]
    );
    assert!(product_ids(&sink, query("PAC061", "CAN")).await.is_empty());

    let mut state_scoped = query("PAC061", "CON");
    state_scoped.state = Some("PA".to_string());
    assert_eq!(product_ids(&sink, state_scoped).await, vec![product_id]);
    let mut mismatched_state = query("PAC061", "CAN");
    mismatched_state.state = Some("PA".to_string());
    assert!(product_ids(&sink, mismatched_state).await.is_empty());

    // Negative presence is product-wide and cannot re-admit this VTEC product.
    let mut negative_presence = query("PAC061", "CON");
    negative_presence.has_vtec = Some(false);
    assert!(product_ids(&sink, negative_presence).await.is_empty());
    let mut positive_presence = query("PAC061", "CON");
    positive_presence.has_vtec = Some(true);
    assert_eq!(
        product_ids(&sink, positive_presence).await,
        vec![product_id]
    );

    // Returned feature rows belong only to the matching segment.
    let features = sink
        .list_archived_features(service::FeatureListQuery {
            filters: query("PAC061", "CON"),
            kind: Some(FeatureKind::Polygon),
        })
        .await
        .expect("feature query should succeed");
    assert_eq!(features.items.len(), 1);
    assert_eq!(
        features.items[0]
            .properties
            .get("segment_index")
            .and_then(|value| value.as_i64()),
        Some(1)
    );

    cleanup_rows(&sink, &["SVSCTPPA.TXT"], &[]).await;
}

#[tokio::test]
async fn transmission_and_wind_hail_filters_share_the_matching_segment() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = ["SVSCTPPA.TXT", "NONVTEC-TRANSMISSION.TXT"];
    cleanup_rows(&sink, &names, &[]).await;

    let vtec_id = persist_metadata(
        &sink,
        build_completed_file_metadata(
            names[0],
            1_773_262_080,
            SourceKind::Qbt,
            SVSCTPPA.as_bytes(),
        ),
    )
    .await;
    let plain_id = persist_metadata(
        &sink,
        build_completed_file_metadata(names[1], 1_773_262_081, SourceKind::Qbt, b"plain text"),
    )
    .await;

    sqlx::query(
        "UPDATE product_vtec SET transmission = CASE segment_index WHEN 0 THEN 'operational' ELSE 'test' END WHERE product_id = $1",
    )
    .bind(vtec_id)
    .execute(&sink.pool())
    .await
    .expect("vtec transmission update should succeed");
    sqlx::query("UPDATE products SET transmission = 'exercise' WHERE id = $1")
        .bind(vtec_id)
        .execute(&sink.pool())
        .await
        .expect("product transmission update should succeed");
    sqlx::query("UPDATE products SET transmission = 'exercise' WHERE id = $1")
        .bind(plain_id)
        .execute(&sink.pool())
        .await
        .expect("plain transmission update should succeed");

    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                transmission: Some("TEST".to_string()),
                county: Some("PAC061".to_string()),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![vtec_id]
    );
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                transmission: Some("operationAL".to_string()),
                county: Some("PAC061".to_string()),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );
    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                transmission: Some("operational".to_string()),
                county: Some("PAC013".to_string()),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![vtec_id]
    );
    // products.transmission must not match a VTEC product.
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                transmission: Some("exercise".to_string()),
                county: Some("PAC061".to_string()),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );
    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                transmission: Some("EXERCISE".to_string()),
                filename: Some(names[1].to_string()),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![plain_id]
    );

    sqlx::query("DELETE FROM product_wind_hail WHERE product_id = $1")
        .bind(vtec_id)
        .execute(&sink.pool())
        .await
        .expect("wind hail cleanup should succeed");
    sqlx::query(
        "INSERT INTO product_wind_hail (product_id, segment_index, entry_index, kind, numeric_value, units, comparison, guaranteed_lower_bound)
         VALUES
            ($1, 0, 0, 'max_wind_gust', 70, 'MPH', NULL, 70),
            ($1, 0, 1, 'max_hail_size', 0.5, 'IN', NULL, 0.5),
            ($1, 1, 0, 'max_wind_gust', 60, 'MPH', NULL, 60),
            ($1, 1, 1, 'max_hail_size', 1.0, 'IN', NULL, 1.0),
            ($1, 1, 2, 'legacy_hail', 2.0, 'IN', '<', NULL)",
    )
    .bind(vtec_id)
    .execute(&sink.pool())
    .await
    .expect("wind hail rows should insert");

    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                county: Some("PAC061".to_string()),
                min_wind_mph: Some(60.0),
                min_hail_inches: Some(1.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![vtec_id]
    );
    // Segment 0 has wind but only 0.5 inch hail; cross-segment matching must fail.
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                county: Some("PAC013".to_string()),
                min_wind_mph: Some(60.0),
                min_hail_inches: Some(1.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );
    // A strict upper limit has a NULL guaranteed lower bound and cannot satisfy a minimum.
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                county: Some("PAC061".to_string()),
                wind_hail_kind: Some("legacy_hail".to_string()),
                min_hail_inches: Some(1.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );
    // Requested wind kinds do not include a hail code.
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                county: Some("PAC061".to_string()),
                wind_hail_kind: Some("max_hail_size".to_string()),
                min_wind_mph: Some(60.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );

    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn lsr_state_and_spatial_filters_match_the_same_report_ordinal() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    cleanup_rows(&sink, &["LSR-STATE-SPATIAL.TXT"], &[]).await;

    let product_id = persist_metadata(
        &sink,
        build_completed_file_metadata(
            "LSR-STATE-SPATIAL.TXT",
            1_773_262_100,
            SourceKind::Qbt,
            b"plain text",
        ),
    )
    .await;
    sqlx::query(
        "INSERT INTO product_search_points (product_id, source_kind, source_index, segment_index, report_state, latitude, longitude, point_geom)
         VALUES
            ($1, 'lsr', 0, NULL, 'PA', 40.0, -77.0, ST_SetSRID(ST_MakePoint(-77.0, 40.0), 4326)),
            ($1, 'lsr', 1, NULL, 'OH', 41.0, -78.0, ST_SetSRID(ST_MakePoint(-78.0, 41.0), 4326))",
    )
    .bind(product_id)
    .execute(&sink.pool())
    .await
    .expect("lsr points should insert");

    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                state: Some("PA".to_string()),
                lat: Some(40.0),
                lon: Some(-77.0),
                distance_miles: Some(5.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![product_id]
    );
    // The PA report is far away; the nearby report is in OH.
    assert!(
        product_ids(
            &sink,
            service::ProductListQuery {
                state: Some("PA".to_string()),
                lat: Some(41.0),
                lon: Some(-78.0),
                distance_miles: Some(5.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .is_empty()
    );
    assert_eq!(
        product_ids(
            &sink,
            service::ProductListQuery {
                state: Some("OH".to_string()),
                lat: Some(41.0),
                lon: Some(-78.0),
                distance_miles: Some(5.0),
                limit: 10,
                ..Default::default()
            }
        )
        .await,
        vec![product_id]
    );

    cleanup_rows(&sink, &["LSR-STATE-SPATIAL.TXT"], &[]).await;
}

#[tokio::test]
async fn segment_scope_applies_before_feature_facet_and_cell_paging() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    cleanup_rows(&sink, &["SVSCTPPA-SCOPED.TXT"], &[]).await;

    // Change segment 0's geometry and segment 1's phenomenon while keeping the real fixture structure.
    let bulletin = SVSCTPPA
        .replacen(
            "LAT...LON 4060 7744 4046 7748 4032 7770 4027 7814\n      4034 7815 4044 7811",
            "LAT...LON 3000 8000 3000 8005 3005 8005 3005 8000",
            1,
        )
        .replace("/O.CON.KCTP.SV.W.0009", "/O.CON.KCTP.FF.W.0009");
    persist_metadata(
        &sink,
        build_completed_file_metadata(
            "SVSCTPPA-SCOPED.TXT",
            1_773_262_200,
            SourceKind::Qbt,
            bulletin.as_bytes(),
        ),
    )
    .await;

    let facets = sink
        .list_facet_aggregate(service::FacetAggregateQuery {
            filters: service::ProductListQuery {
                county: Some("PAC061".to_string()),
                limit: 100,
                ..Default::default()
            },
            dimension: FacetDimension::Phenomena,
            limit: 20,
        })
        .await
        .expect("facet query should succeed");
    assert_eq!(
        facets
            .items
            .iter()
            .map(|item| (item.value.as_str(), item.count))
            .collect::<Vec<_>>(),
        vec![("FF", 1)]
    );

    // Paging applies after scoping: segment 0 polygon must be the only returned row.
    let features = sink
        .list_archived_features(service::FeatureListQuery {
            filters: service::ProductListQuery {
                county: Some("PAC013".to_string()),
                limit: 1,
                ..Default::default()
            },
            kind: Some(FeatureKind::Polygon),
        })
        .await
        .expect("feature query should succeed");
    assert_eq!(features.items.len(), 1);
    assert_eq!(
        features.items[0]
            .properties
            .get("segment_index")
            .and_then(|value| value.as_i64()),
        Some(0)
    );

    // A spatial window over segment 0 must not match a query scoped to segment 1.
    let wrong_window = service::ProductListQuery {
        county: Some("PAC061".to_string()),
        min_lat: Some(29.5),
        max_lat: Some(30.5),
        min_lon: Some(-80.5),
        max_lon: Some(-79.5),
        limit: 10,
        ..Default::default()
    };
    assert!(product_ids(&sink, wrong_window.clone()).await.is_empty());
    let features = sink
        .list_archived_features(service::FeatureListQuery {
            filters: wrong_window.clone(),
            kind: Some(FeatureKind::Polygon),
        })
        .await
        .expect("feature query should succeed");
    assert!(features.items.is_empty());
    let cells = sink
        .list_cell_aggregate(service::CellAggregateQuery {
            filters: wrong_window,
            measure: service::CellMeasure::ProductCount,
            precision: 3,
            limit: 10,
        })
        .await
        .expect("cell query should succeed");
    assert!(cells.items.is_empty());

    // The matching segment window still contributes cells for the same product.
    let matched_window = service::ProductListQuery {
        county: Some("PAC061".to_string()),
        min_lat: Some(39.5),
        max_lat: Some(41.0),
        min_lon: Some(-78.5),
        max_lon: Some(-76.5),
        limit: 10,
        ..Default::default()
    };
    let cells = sink
        .list_cell_aggregate(service::CellAggregateQuery {
            filters: matched_window.clone(),
            measure: service::CellMeasure::ProductCount,
            precision: 3,
            limit: 10,
        })
        .await
        .expect("cell query should succeed");
    assert!(!cells.items.is_empty());
    assert!(cells.items.iter().all(|item| item.count >= 1));
    assert_eq!(product_ids(&sink, matched_window).await.len(), 1);

    cleanup_rows(&sink, &["SVSCTPPA-SCOPED.TXT"], &[]).await;
}
