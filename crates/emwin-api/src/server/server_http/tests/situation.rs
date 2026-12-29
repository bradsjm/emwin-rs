//! The archive reads must share authentication, reject bad selectors before SQL,
//! and distinguish missing storage from an empty archive. Direct query tests cannot
//! verify router middleware, URL decoding, OpenAPI registration or GeoJSON envelopes.
use super::{build_state, test_state, test_state_with_auth};
use crate::server::build_router;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn get(app: &Router, path: &str, expected: StatusCode) -> Value {
    let response = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(
        status,
        expected,
        "{path}: {}",
        String::from_utf8_lossy(&bytes)
    );
    if expected == StatusCode::OK {
        serde_json::from_slice(&bytes).unwrap()
    } else {
        Value::Null
    }
}

const ROUTES: [&str; 4] = [
    "/v1/situation/point?lat=41&lon=-96",
    "/v1/situation/layers/warnings",
    "/v1/situation/hotspots?min_lat=40&max_lat=41&min_lon=-97&max_lon=-96",
    "/v1/situation/summary",
];

#[tokio::test]
async fn situation_routes_require_storage_and_follow_the_openapi_security_setting() {
    for auth in [false, true] {
        let state = if auth {
            test_state_with_auth(10, "test-token")
        } else {
            test_state(10)
        };
        let app = build_router(state, None).unwrap();
        let spec = get(&app, "/openapi.json", StatusCode::OK).await;
        assert!(
            spec["tags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tag| tag["name"] == "situation")
        );
        get(
            &app,
            "/v1/incidents/KPAH/TO/W/38/2021/context",
            if auth {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            },
        )
        .await;
        let context = &spec["paths"]["/v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/context"]
            ["get"];
        assert_eq!(context["tags"][0], "incidents");
        assert_eq!(context["security"].is_array(), auth);
        for route in ROUTES {
            get(
                &app,
                route,
                if auth {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                },
            )
            .await;
            let pattern = route
                .split('?')
                .next()
                .unwrap()
                .replace("warnings", "{layer}");
            let op = &spec["paths"][pattern]["get"];
            assert_eq!(op["tags"][0], "situation");
            assert_eq!(op["security"].is_array(), auth);
            assert!(
                op["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"]
                        == if route.contains("point") {
                            "lat"
                        } else {
                            "min_lat"
                        })
            );
        }
        for schema in [
            "LsrLabel",
            "LsrEnrichment",
            "NarrativeTopic",
            "NarrativeEvidence",
            "NarrativeChange",
            "WarningEvolution",
            "SituationCollection",
            "SituationSummary",
            "SituationLayer",
        ] {
            assert!(
                spec["components"]["schemas"][schema].is_object(),
                "{schema}"
            );
        }
    }
}

#[tokio::test]
async fn situation_rejects_unknown_layers_invalid_windows_and_partial_bounds() {
    let app = build_router(test_state(10), None).unwrap();
    for path in [
        "/v1/incidents/KPAH/TO/W/38/0/context",
        "/v1/incidents/KPAH/TO/W/38/2021/context?at=bad",
    ] {
        get(&app, path, StatusCode::BAD_REQUEST).await;
    }
    for suffix in [
        "point?lat=99&lon=0",
        "point?lat=1&lon=NaN",
        "point?lat=0&lon=0&since=2021-12-11T03:00Z&at=2021-12-13T03:00Z",
        "layers/nope",
        "layers/lsr?lsr_label=location_only",
        "layers/lsr?lsr_label=road_closed&lsr_label=tree_damage",
        "layers/warnings?lsr_label=tree_damage",
        "layers/warnings?start=2025-01-01T00:00:00Z",
        "layers/mcd?active_at=2025-01-01T00:00:00Z",
        "layers/ero?start=bad",
        "layers/ero?start=2025-01-01T00:00:00Z&valid_at=2025-01-01T12:00:00Z",
        "layers/lsr?valid_at=2025-01-01T00:00:00Z",
        "layers/lsr?limit=2001",
        "layers/lsr?min_lat=0",
        "hotspots",
        "hotspots?min_lat=0&max_lat=1&min_lon=0&max_lon=1&precision=7",
        "summary?window_minutes=0",
        "summary?top_n=11",
        "summary?min_lat=1&max_lat=0&min_lon=0&max_lon=1",
        "summary?window_minutes=9223372036854775807",
    ] {
        get(
            &app,
            &format!("/v1/situation/{suffix}"),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
}

#[tokio::test]
async fn situation_empty_archive_has_valid_collections_and_zero_counts() {
    let Ok(url) = std::env::var("EMWIN_PG_TEST_DATABASE_URL") else {
        return;
    };
    let sink = emwin_db::PostgresMetadataSink::connect(emwin_db::PostgresConfig::new(url))
        .await
        .unwrap();
    let live = emwin_live::test_support::runtime().archive(sink).build();
    let app = build_router(build_state(10, live, None), None).unwrap();
    for layer in ["warnings", "watches", "lsr", "mcd", "ero", "spc_outlook"] {
        let selector = if matches!(layer, "warnings" | "watches") {
            "active_at"
        } else {
            "end"
        };
        let body = get(
            &app,
            &format!("/v1/situation/layers/{layer}?{selector}=1900-01-01T00:00:00Z"),
            StatusCode::OK,
        )
        .await;
        assert_eq!(body["layer"], layer);
        assert_eq!(body["type"], "FeatureCollection");
        assert!(body["generated_at"].is_string());
        assert_eq!(body["features"], json!([]));
    }
    get(
        &app,
        "/v1/incidents/KPAH/TO/W/38/2021/context?at=1900-01-01T00:00:00Z",
        StatusCode::NOT_FOUND,
    )
    .await;
    let point = get(
        &app,
        "/v1/situation/point?lat=41&lon=-96&at=1900-01-01T00:00:00Z",
        StatusCode::OK,
    )
    .await;
    assert_eq!(point["since"], "1899-12-31T23:00:00Z");
    assert_eq!(point["unknown"], json!([]));
    let cells = get(
        &app,
        &format!("{}&end=1900-01-01T00:00:00Z", ROUTES[2]),
        StatusCode::OK,
    )
    .await;
    assert_eq!(cells["features"], json!([]));
    assert!(cells.get("layer").is_none());
    let summary = get(
        &app,
        "/v1/situation/summary?end=1900-01-01T00:00:00Z",
        StatusCode::OK,
    )
    .await;
    assert_eq!(summary["start"], "1899-12-31T23:00:00Z");
    assert_eq!(summary["top_states"], json!([]));
    assert_eq!(summary["active_incident_count"], 0);
}
