//! Streams must reject invalid filters and deliver new events across server restarts.
//! Testing serialized payloads alone cannot detect a stale reconnect ID suppressing delivery.
use super::{
    archive_issue_payload, empty_events_query, incident_event_payload, test_state,
    test_state_with_archive,
};
use crate::server::build_router;
use crate::server::server_http::archive::archive_issue_handler;
use crate::server::server_http::streams::{events_handler, incident_events_handler};
use crate::server::types::IncidentEventsQuery;
use axum::body::to_bytes;
use axum::extract::connect_info::MockConnectInfo;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{Request, StatusCode};
use emwin_db::MetadataSink;
use emwin_service::SourceKind;
use futures::StreamExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tempfile::tempdir;
use tower::ServiceExt;

#[tokio::test]
async fn events_handler_rejects_when_client_limit_reached() {
    let state = test_state(1);
    state.connected_clients.store(1, Ordering::Relaxed);

    let result = events_handler(
        State(state),
        ConnectInfo("127.0.0.1:4000".parse().expect("valid socket addr")),
        Query(empty_events_query()),
    )
    .await;

    assert!(matches!(result, Err((StatusCode::TOO_MANY_REQUESTS, _))));
}

#[tokio::test]
async fn events_handler_invalid_query_does_not_leak_client_slot() {
    let state = test_state(1);

    let result = events_handler(
        State(Arc::clone(&state)),
        ConnectInfo("127.0.0.1:4000".parse().expect("valid socket addr")),
        Query(crate::server::types::EventsQuery {
            min_size: Some(10),
            max_size: Some(1),
            ..empty_events_query()
        }),
    )
    .await;

    assert!(matches!(result, Err((StatusCode::BAD_REQUEST, _))));
    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn malformed_stream_filters_never_open_a_subscription() {
    let state = test_state_with_archive(1);
    let app = build_router(Arc::clone(&state), None)
        .expect("router")
        .layer(MockConnectInfo(
            "127.0.0.1:4000"
                .parse::<std::net::SocketAddr>()
                .expect("peer"),
        ));
    for uri in [
        "/v1/streams/products?has_vtec=maybe",
        "/v1/streams/products?etn=12,abc",
        "/v1/streams/incidents?etn=oops",
        "/v1/streams/products?min_wind_mph=NaN",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test]
async fn events_handler_releases_client_slot_when_stream_dropped() {
    let state = test_state(1);

    let stream = events_handler(
        State(Arc::clone(&state)),
        ConnectInfo("127.0.0.1:4000".parse().expect("valid socket addr")),
        Query(empty_events_query()),
    )
    .await
    .expect("stream should build");

    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 1);
    drop(stream);
    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn incidents_endpoint_returns_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let app = build_router(state, None).expect("router should build");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/incidents")
                .method("GET")
                .body(axum::body::Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn old_four_part_incident_routes_do_not_resolve() {
    let app = build_router(test_state(10), None).expect("router should build");
    for (path, status) in [
        ("/v1/incidents/KOAX/FF/W/2001", StatusCode::NOT_FOUND),
        (
            "/v1/incidents/KOAX/FF/W/2001/products",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), status, "path={path}");
    }
}

#[tokio::test]
async fn year_qualified_incident_routes_validate_event_year() {
    let app = build_router(test_state(10), None).expect("router should build");
    for path in [
        "/v1/incidents/KOAX/FF/W/2001/0",
        "/v1/incidents/KOAX/FF/W/2001/10000",
        "/v1/incidents/KOAX/FF/W/2001/not-a-year",
        "/v1/incidents/KOAX/FF/W/2001/0/products",
        "/v1/incidents/KOAX/FF/W/2001/not-a-year/products",
        "/v1/incidents?event_year=0",
        "/v1/incidents?event_year=10000",
        "/v1/incidents?event_year=not-a-year",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    }
    for path in [
        "/v1/incidents/KOAX/FF/W/2001/2025",
        "/v1/incidents/KOAX/FF/W/2001/2025/products",
        "/v1/incidents?event_year=2025",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");
        assert_eq!(
            response.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "path={path}"
        );
    }
}

#[tokio::test]
async fn incident_events_endpoint_returns_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let result = incident_events_handler(
        State(state),
        ConnectInfo("127.0.0.1:4000".parse().expect("valid socket addr")),
        Query(IncidentEventsQuery {
            action: None,
            office: None,
            phenomena: None,
            significance: None,
            status: None,
            etn: None,
        }),
    )
    .await;

    assert!(matches!(result, Err((StatusCode::SERVICE_UNAVAILABLE, _))));
}

#[tokio::test]
async fn incident_events_handler_streams_incident_change_payloads() {
    let mut state = test_state_with_archive(10);
    let (_shutdown, rx) = tokio::sync::watch::channel(false);
    Arc::get_mut(&mut state).expect("unique state").shutdown_rx = rx;
    let response = build_router(Arc::clone(&state), None)
        .expect("router")
        .layer(MockConnectInfo(
            "127.0.0.1:4000"
                .parse::<std::net::SocketAddr>()
                .expect("peer"),
        ))
        .oneshot(
            Request::builder()
                .uri("/v1/streams/incidents?action=created&office=KOAX&etn=2001&status=active")
                .header("last-event-id", "42")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    state
        .incident_event_tx
        .send(crate::server::types::IncidentBroadcastEvent {
            id: 1,
            payload: incident_event_payload(),
        })
        .expect("stream subscribed");
    let mut body = response.into_body().into_data_stream();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), body.next())
        .await
        .expect("new event should not wait for old IDs")
        .expect("event")
        .expect("body");
    let text = std::str::from_utf8(&frame).expect("UTF-8 event");
    assert!(text.lines().any(|line| line == "id: 1"));
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("event data");
    let json: serde_json::Value = serde_json::from_str(data).expect("incident JSON");
    assert_eq!(json["action"], "created");
    assert_eq!(json["trigger"], "persist");
    assert_eq!(json["incident"]["office"], "KOAX");
    assert_eq!(json["incident"]["event_year"], 2025);
    assert_eq!(
        json["incident"]["detail_url"],
        "/v1/incidents/KOAX/FF/W/2001/2025"
    );
    assert_eq!(
        json["incident"]["products_url"],
        "/v1/incidents/KOAX/FF/W/2001/2025/products"
    );
}

#[tokio::test]
async fn archive_product_raw_endpoint_returns_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let app = build_router(state, None).expect("router should build");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/products/1/raw")
                .method("GET")
                .body(axum::body::Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn archive_issues_endpoint_returns_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let app = build_router(state, None).expect("router should build");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/issues")
                .method("GET")
                .body(axum::body::Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn archive_issue_endpoint_returns_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let result = archive_issue_handler(State(state), axum::extract::Path(7)).await;

    assert!(matches!(result, Err((StatusCode::SERVICE_UNAVAILABLE, _))));
}

#[tokio::test]
async fn feature_and_aggregate_endpoints_return_service_unavailable_without_archive_database() {
    let state = test_state(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/features",
        "/v1/features/geojson",
        "/v1/aggregates/facets?dimension=office",
        "/v1/aggregates/timeseries?measure=product_count&start=2025-03-05T12:00:00Z&end=2025-03-05T13:00:00Z&bucket=hour",
        "/v1/aggregates/cells?measure=product_count&precision=5&min_lat=41.0&max_lat=42.0&min_lon=-97.0&max_lon=-95.0",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(
            response.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "path={path}"
        );
    }
}

#[tokio::test]
async fn feature_and_aggregate_endpoints_reject_invalid_bbox_queries() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/features?min_lat=41.0&max_lat=42.0&min_lon=-97.0",
        "/v1/aggregates/facets?dimension=office&min_lat=42.0&max_lat=41.0&min_lon=-97.0&max_lon=-95.0",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    }
}

#[tokio::test]
async fn archive_routes_parse_flat_numeric_filters_before_validation() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/products?lat=41.42",
        "/v1/features?min_lat=41.0&max_lat=42.0&min_lon=-97.0",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should read");
        let text = String::from_utf8(body.to_vec()).expect("body should be utf8");
        assert!(
            !text.contains("Failed to deserialize query string"),
            "path={path} body={text}"
        );
    }
}

#[tokio::test]
async fn archive_routes_reject_invalid_filter_values() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/products?has_issues=maybe",
        "/v1/products?min_size=9223372036854775808",
        "/v1/features?max_size=18446744073709551615",
        "/v1/features?min_hail_inches=NaN",
        "/v1/features?has_vtec=perhaps",
        "/v1/aggregates/facets?dimension=office&has_hvtec=sometimes",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    }
}

#[tokio::test]
async fn archive_product_route_rejects_invalid_size_range() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    let path = "/v1/products?min_size=10&max_size=1";
    let response = app
        .oneshot(
            Request::builder()
                .uri(path)
                .method("GET")
                .body(axum::body::Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");
    let text = String::from_utf8(body.to_vec()).expect("body should be utf8");
    assert!(
        text.contains("min_size must be less than or equal to max_size"),
        "body={text}"
    );
}

#[tokio::test]
async fn archive_routes_reject_nested_filter_forms() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/products?filters.lat=41.42",
        "/v1/features?filters[lat]=41.42",
        "/v1/aggregates/facets?dimension=office&filters.office=KOAX",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should read");
        let text = String::from_utf8(body.to_vec()).expect("body should be utf8");
        assert!(
            text.contains("unsupported nested archive filter parameter"),
            "path={path} body={text}"
        );
    }
}

#[tokio::test]
async fn archive_routes_reject_invalid_enum_filters() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/features?kind=bogus",
        "/v1/aggregates/facets?dimension=bogus",
        "/v1/aggregates/timeseries?measure=bogus&start=2025-03-05T12:00:00Z&end=2025-03-05T13:00:00Z&bucket=hour",
        "/v1/aggregates/cells?measure=bogus&precision=5",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    }
}

#[tokio::test]
async fn cell_aggregate_route_requires_bbox_and_capped_precision() {
    let state = test_state_with_archive(10);
    let app = build_router(state, None).expect("router should build");

    for path in [
        "/v1/aggregates/cells?measure=product_count&precision=5",
        "/v1/aggregates/cells?measure=product_count&precision=7&min_lat=41.0&max_lat=42.0&min_lon=-97.0&max_lon=-95.0",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}");
    }
}

#[tokio::test]
async fn archive_product_and_issue_routes_return_success_when_test_database_is_configured() {
    let Some(database_url) = std::env::var("EMWIN_PG_TEST_DATABASE_URL").ok() else {
        return;
    };

    let mut config = emwin_db::PostgresConfig::new(database_url);
    config.application_name = "emwin-cli-http-test".to_string();
    let sink = emwin_db::PostgresMetadataSink::connect(config)
        .await
        .expect("postgres sink should connect");

    let filename = "HTTP-ARCHIVE-KOAX-1.TXT";
    let cleanup = || async {
        // A source outlives a product unless the fixture deletes it explicitly.
        sqlx::query(
            "DELETE FROM alerting.source_events AS event USING products AS product
             WHERE product.filename = $1 AND (
                (event.source_kind = 'product_available' AND event.source_id = product.id::text)
                OR (event.source_kind = 'incident_change'
                    AND event.payload_json #>> '{incident,latest_product_id}' = product.id::text)
             )",
        )
        .bind(filename)
        .execute(&sink.pool())
        .await
        .expect("remove fixture source events");
        sqlx::query(
            "DELETE FROM incidents USING products WHERE products.filename = $1
                     AND products.id IN (incidents.first_product_id, incidents.latest_product_id)",
        )
        .bind(filename)
        .execute(&sink.pool())
        .await
        .expect("remove fixture incident");
        sqlx::query("DELETE FROM products WHERE filename = $1")
            .bind(filename)
            .execute(&sink.pool())
            .await
            .expect("remove fixture product");
    };
    cleanup().await;

    let temp = tempdir().expect("tempdir should exist");
    let payload_path = temp.path().join("http-test.txt");
    let metadata_path = temp.path().join("http-test.json");
    let payload_bytes = br#"000
WUUS53 KOAX 051200
SVROAX

Severe Thunderstorm Warning
National Weather Service Omaha/Valley NE
1200 PM CST Wed Mar 5 2025

NEC001-051300-
/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/

LAT...LON 4143 9613 4145 9610 4140 9608 4138 9612
TIME...MOT...LOC 1200Z 300DEG 25KT 4143 9613 4140 9608
"#;
    std::fs::write(&payload_path, payload_bytes).expect("payload file should write");
    std::fs::write(&metadata_path, b"{\"ok\":true}").expect("metadata file should write");

    let metadata = emwin_db::build_completed_file_metadata(
        filename,
        1_741_182_000,
        SourceKind::Qbt,
        payload_bytes,
    );
    let filename_key = metadata.filename.clone();
    let timestamp = i64::try_from(metadata.timestamp_utc).expect("timestamp should fit");
    sink.persist(emwin_db::PersistedRequest {
        request_key: filename_key.clone(),
        metadata,
        blobs: vec![
            emwin_db::StoredBlob {
                role: emwin_db::BlobRole::Payload,
                location: url::Url::from_file_path(&payload_path)
                    .expect("payload file url should build")
                    .to_string(),
                size_bytes: payload_bytes.len(),
                content_type: Some("text/plain".to_string()),
            },
            emwin_db::StoredBlob {
                role: emwin_db::BlobRole::MetadataSidecar,
                location: url::Url::from_file_path(&metadata_path)
                    .expect("metadata file url should build")
                    .to_string(),
                size_bytes: 11,
                content_type: Some("application/json".to_string()),
            },
        ],
    })
    .await
    .expect("persist should succeed");

    let product_id: i64 = sqlx::query_scalar(
        "SELECT id FROM products WHERE filename = $1 AND source_timestamp_utc = $2",
    )
    .bind(&filename_key)
    .bind(timestamp)
    .fetch_one(&sink.pool())
    .await
    .expect("product should exist");

    sqlx::query(
        "INSERT INTO product_search_points (product_id, source_kind, source_index, latitude, longitude, point_geom)
         VALUES ($1, 'manual', 0, 41.5, -95.5, ST_SetSRID(ST_MakePoint(-95.5, 41.5), 4326))
         ON CONFLICT DO NOTHING",
    )
    .bind(product_id)
    .execute(&sink.pool())
    .await
    .expect("search point insert should succeed");
    let issue_id: i64 = sqlx::query_scalar(
        "INSERT INTO product_issues (product_id, kind, code, message, line)
         VALUES ($1, 'text_product_parse', 'invalid_wmo_header', 'failed', NULL)
         RETURNING id",
    )
    .bind(product_id)
    .fetch_one(&sink.pool())
    .await
    .expect("issue insert should succeed");

    let state = super::build_state(
        10,
        emwin_live::test_support::runtime()
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .archive(sink.clone())
            .build(),
        None,
    );
    let app = build_router(state, None).expect("router should build");

    let paths = vec![
        "/v1/products?office=OAX&family=nws_text_product&filename=HTTP-ARCHIVE-KOAX-1.TXT"
            .to_string(),
        format!("/v1/products/{product_id}"),
        format!("/v1/products/{product_id}/raw"),
        format!("/v1/issues?product_id={product_id}"),
        format!("/v1/issues/{issue_id}"),
    ];
    for path in paths {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&path)
                    .method("GET")
                    .body(axum::body::Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), StatusCode::OK, "path={path}");

        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should read");
        if path.ends_with("/raw") {
            assert_eq!(body.as_ref(), payload_bytes, "path={path}");
            continue;
        }

        let json: serde_json::Value = serde_json::from_slice(&body).expect("json should parse");
        if path
            == "/v1/products?office=OAX&family=nws_text_product&filename=HTTP-ARCHIVE-KOAX-1.TXT"
        {
            assert_eq!(json["items"][0]["product_id"], product_id, "path={path}");
            assert_eq!(
                json["items"][0]["detail_url"],
                format!("/v1/products/{product_id}"),
                "path={path}"
            );
        } else if path == format!("/v1/products/{product_id}") {
            assert_eq!(json["product"]["product_id"], product_id, "path={path}");
            assert_eq!(
                json["product"]["raw_url"],
                format!("/v1/products/{product_id}/raw"),
                "path={path}"
            );
        } else if path == format!("/v1/issues?product_id={product_id}") {
            assert_eq!(json["items"][0]["id"], issue_id, "path={path}");
            assert_eq!(
                json["items"][0]["product_url"],
                format!("/v1/products/{product_id}"),
                "path={path}"
            );
        } else if path == format!("/v1/issues/{issue_id}") {
            assert_eq!(json["issue"]["id"], issue_id, "path={path}");
            assert_eq!(
                json["issue"]["detail_url"],
                format!("/v1/issues/{issue_id}"),
                "path={path}"
            );
        }
    }

    cleanup().await;
}

#[tokio::test]
async fn archive_issue_payload_serializes_related_urls() {
    let payload = archive_issue_payload();
    let json = serde_json::to_value(&payload).expect("payload should serialize");
    assert_eq!(json["id"], 7);
    assert_eq!(json["code"], "invalid_wmo_header");
    assert_eq!(json["detail_url"], "/v1/issues/7");
    assert_eq!(json["product_url"], "/v1/products/42");
}
