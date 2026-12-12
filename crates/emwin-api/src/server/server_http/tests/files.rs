// Check the response a client receives. Inspecting retained parser metadata would
// miss a summary or missing fields in the serialized detail projection.
use super::build_state;
use crate::server::build_router;
use crate::server::server_http::operational::files_handler;
use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{Request, StatusCode};
use emwin_service::SourceKind;
use tower::ServiceExt;

#[tokio::test]
async fn files_download_accepts_url_encoded_nested_filename() {
    let state = build_state(
        10,
        emwin_live::test_support::runtime()
            .retained_files(vec![(
                "nested/my file.txt".to_string(),
                b"hello world".to_vec(),
                1,
                SourceKind::Qbt,
            )])
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .build(),
        None,
    );

    let app = build_router(state.clone(), None).expect("router should build");

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/files/nested%2Fmy%20file.txt")
                .method("GET")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body should read");
    assert_eq!(&body[..], b"hello world");
}

#[tokio::test]
async fn files_endpoint_serializes_enriched_metadata() {
    let state = build_state(
        10,
        emwin_live::test_support::runtime()
            .retained_files(vec![(
                "TAFPDKGA.TXT".to_string(),
                b"000
FTUS42 KFFC 022320
TAFPDK
Body
"
                .to_vec(),
                1,
                SourceKind::Qbt,
            )])
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .build(),
        None,
    );

    let Json(response) = files_handler(State(state)).await;
    let file = serde_json::to_value(&response.files[0]).expect("file response should serialize");
    assert_eq!(file["filename"], "TAFPDKGA.TXT");
    assert_eq!(file["download_url"], "/v1/files/TAFPDKGA.TXT");
    let product = &file["product"];
    assert_eq!(product["schema_version"], 2);
    assert_eq!(product["pil"], "TAF");
    assert!(
        product["title"]
            .as_str()
            .is_some_and(|title| !title.is_empty())
    );
    assert_eq!(product["header"]["kind"], "afos");
    assert_eq!(product["header"]["ttaaii"], "FTUS42");
    assert!(product.get("issues").is_none());
    assert!(product.get("parsed").is_none());
    assert!(product.get("wmo_header").is_none());
    assert!(product["office"].get("office_name").is_none());
}
