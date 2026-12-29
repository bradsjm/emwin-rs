//! Incident SSE streams warn filtered clients before the next matching change.
use super::{incident_change, incident_change_with_etn, test_state_with_archive};
use crate::server::build_router;
use crate::server::types::AppState;
use axum::body::BodyDataStream;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use futures::StreamExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tower::ServiceExt;

/// Open one filtered incident stream through the production router.
async fn open_incident_stream(state: &Arc<AppState>) -> axum::response::Response {
    build_router(Arc::clone(state), None)
        .expect("router")
        .layer(MockConnectInfo(
            "127.0.0.1:4000"
                .parse::<std::net::SocketAddr>()
                .expect("peer"),
        ))
        .oneshot(
            Request::builder()
                .uri("/v1/streams/incidents?office=KOAX&etn=2001")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("response")
}

/// Read one SSE frame from a response body with a bounded wait.
async fn next_frame(body: &mut BodyDataStream) -> String {
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.next())
        .await
        .expect("SSE frame should arrive")
        .expect("SSE stream should yield a frame")
        .expect("SSE frame should read");
    std::str::from_utf8(&frame)
        .expect("SSE frame should be UTF-8")
        .to_string()
}

/// Assert one unnumbered warning frame and return its JSON payload.
fn warning_payload(frame: &str) -> serde_json::Value {
    assert!(!frame.lines().any(|line| line.starts_with("id:")));
    assert!(frame.lines().any(|line| line == "event: warning"));
    let data = frame
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("warning frame should contain data");
    serde_json::from_str(data).expect("warning data should be JSON")
}

#[tokio::test]
async fn incident_events_handler_warns_on_upstream_lag_before_next_change() {
    let mut state = test_state_with_archive(10);
    let (_shutdown, rx) = tokio::sync::watch::channel(false);
    Arc::get_mut(&mut state).unwrap().shutdown_rx = rx;
    let response = open_incident_stream(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let runtime = state.services.runtime.as_ref();
    let (tx, rx) = tokio::sync::broadcast::channel(1);
    for _ in 0..8 {
        tx.send(incident_change()).unwrap();
    }
    drop(tx);
    emwin_live::test_support::relay_incidents(runtime, rx).await;
    let mut body = response.into_body().into_data_stream();
    let warning = warning_payload(&next_frame(&mut body).await);
    assert_eq!(warning["source"], "upstream");
    assert_eq!(warning["dropped"], 7);
    assert_eq!(warning["peer"], "127.0.0.1:4000");
    assert!(
        warning["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    let frame = next_frame(&mut body).await;
    assert!(frame.lines().any(|line| line == "id: 1"));
    assert!(frame.lines().any(|line| line == "event: incident_change"));
    drop(body);
    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn incident_events_handler_warns_on_client_lag_before_next_change() {
    let mut state = test_state_with_archive(10);
    let (_shutdown, rx) = tokio::sync::watch::channel(false);
    Arc::get_mut(&mut state).unwrap().shutdown_rx = rx;
    let response = open_incident_stream(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let runtime = state.services.runtime.as_ref();
    let capacity = emwin_live::test_support::incident_broadcast_capacity();
    let filtered = incident_change_with_etn(9999);
    for _ in 0..capacity {
        emwin_live::test_support::publish_incident_change(runtime, filtered.clone());
    }
    emwin_live::test_support::publish_incident_change(runtime, incident_change());
    let mut body = response.into_body().into_data_stream();
    let warning = warning_payload(&next_frame(&mut body).await);
    assert_eq!(warning["source"], "client");
    assert_eq!(warning["dropped"], 1);
    assert_eq!(warning["peer"], "127.0.0.1:4000");
    let frame = next_frame(&mut body).await;
    assert!(frame.lines().any(|line| line == "event: incident_change"));
    let data = frame
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("event data");
    let json: serde_json::Value = serde_json::from_str(data).expect("incident JSON");
    assert_eq!(json["incident"]["etn"], 2001);
    assert_eq!(json["change_facts_v1"]["first_observation"], "new_issuance");
    assert_eq!(
        json["change_facts_v1"]["reasons"],
        serde_json::json!(["created"])
    );
    drop(body);
    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn incident_events_handler_reports_simultaneous_client_and_upstream_losses() {
    let mut state = test_state_with_archive(10);
    let (_shutdown, rx) = tokio::sync::watch::channel(false);
    Arc::get_mut(&mut state).unwrap().shutdown_rx = rx;
    let response = open_incident_stream(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let runtime = state.services.runtime.as_ref();
    let capacity = emwin_live::test_support::incident_broadcast_capacity();
    let filtered = incident_change_with_etn(9999);
    // The first marker is lost to client lag and must count as one queue message.
    emwin_live::test_support::publish_incident_lagged(runtime, 9);
    for _ in 0..capacity {
        emwin_live::test_support::publish_incident_change(runtime, filtered.clone());
    }
    // The second marker survives overflow and reports its own upstream count.
    emwin_live::test_support::publish_incident_lagged(runtime, 5);
    emwin_live::test_support::publish_incident_change(runtime, incident_change());
    let mut body = response.into_body().into_data_stream();
    let client_warning = warning_payload(&next_frame(&mut body).await);
    assert_eq!(client_warning["source"], "client");
    assert_eq!(client_warning["dropped"], 3);
    let upstream_warning = warning_payload(&next_frame(&mut body).await);
    assert_eq!(upstream_warning["source"], "upstream");
    assert_eq!(upstream_warning["dropped"], 5);
    let frame = next_frame(&mut body).await;
    assert!(frame.lines().any(|line| line == "event: incident_change"));
    drop(body);
    assert_eq!(state.connected_clients.load(Ordering::Relaxed), 0);
}
