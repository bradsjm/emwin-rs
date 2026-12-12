use super::super::types::{
    AppState, ClientGuard, CompletedFileEventPayload, EventFilter, EventsQuery,
    IncidentEventFilter, IncidentEventPayload, IncidentEventsQuery,
};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use emwin_service::LiveEventKind;
use futures::Stream;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::broadcast::{Receiver, error::RecvError};

#[utoipa::path(
    get,
    path = "/v1/streams/products",
    tag = "streams",
    description = "Completed products from the time you subscribe. The server ignores `Last-Event-ID`. Refresh the snapshot after a reconnect or lag warning.",
    params(EventsQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 401, description = "Missing or invalid bearer token.", body = String),
        (status = 200, description = "Server-sent events stream of live feed activity.", body = crate::server::openapi::SseEventEnvelope, content_type = "text/event-stream"),
        (status = 400, description = "Event filter query validation failed.", body = String),
        (status = 429, description = "Concurrent SSE client limit reached.", body = String)
    )
)]
/// Filter live metadata before projecting or serializing it for this client.
pub(super) async fn events_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<EventsQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, (StatusCode, String)> {
    // Validate before consuming a connection slot.
    let filter =
        EventFilter::try_from_query(query).map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    // Release the client slot when the stream ends.
    let guard = acquire_client_guard(&state, peer)?;
    Ok(event_stream(
        guard,
        state.services.subscribe_events(),
        CompletedFileEventPayload::EVENT_NAME,
        move |event| {
            // Ignore receiver telemetry and connection changes on the product endpoint.
            let LiveEventKind::ProductAvailable(metadata) = event.kind else {
                return None;
            };
            filter
                .matches(CompletedFileEventPayload::EVENT_NAME, Some(&metadata))
                .then(|| {
                    (
                        event.id,
                        CompletedFileEventPayload::from_metadata(*metadata),
                    )
                })
        },
    ))
}

#[utoipa::path(
    get,
    path = "/v1/streams/incidents",
    tag = "streams",
    description = "Incident changes from the time you subscribe. The server ignores `Last-Event-ID`. Refresh the snapshot after a reconnect or lag warning.",
    params(IncidentEventsQuery),
    security(("bearer_auth" = [])),
    responses(
        (status = 401, description = "Missing or invalid bearer token.", body = String),
        (status = 200, description = "Server-sent events stream of persisted incident projection changes.", body = crate::server::openapi::SseEventEnvelope, content_type = "text/event-stream"),
        (status = 400, description = "Invalid incident filter.", body = String),
        (status = 429, description = "Concurrent SSE client limit reached.", body = String),
        (status = 503, description = "Archive metadata persistence is not configured.", body = String)
    )
)]
/// Subscribe to changes from the configured archive.
pub(super) async fn incident_events_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<IncidentEventsQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, (StatusCode, String)> {
    if state.services.subscribe_incident_changes().is_none() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "archive database is not configured".to_string(),
        ));
    }
    // Reject invalid incident numbers before reserving a slot.
    let filter = IncidentEventFilter::try_from_query(query)
        .map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    // Release the client slot when the stream ends.
    let guard = acquire_client_guard(&state, peer)?;
    Ok(event_stream(
        guard,
        state.incident_event_tx.subscribe(),
        IncidentEventPayload::EVENT_NAME,
        move |event| {
            filter
                .matches(&event.payload)
                .then_some((event.id, event.payload))
        },
    ))
}

/// Deliver future broadcasts only. IDs are local to the publisher, so a previous
/// connection's ID cannot act as a lower bound after a restart.
fn event_stream<T: Clone + Send + 'static, P: serde::Serialize>(
    guard: ClientGuard,
    rx: Receiver<T>,
    name: &'static str,
    project: impl Fn(T) -> Option<(u64, P)> + Send + 'static,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Keep the guard in the stream until the client disconnects or the stream ends.
    let shutdown = guard.state.shutdown_rx.clone();
    // Use one subscription per client, including while waiting for a matching event.
    let stream = futures::stream::unfold(
        (rx, shutdown, guard, project),
        move |(mut rx, mut shutdown, guard, project)| async move {
            loop {
                // Stop on shutdown even if the receiver has a backlog.
                let received = tokio::select! {
                    biased;
                    _ = shutdown.changed() => return None,
                    received = rx.recv() => received,
                };
                // Serialize only the selected payload, without a second JSON value tree.
                let frame = match received {
                    Ok(event) => {
                        // Skip broadcasts that do not match this subscription.
                        let Some((id, payload)) = project(event) else {
                            continue;
                        };
                        Event::default().id(id.to_string()).event(name).data(
                            serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string()),
                        )
                    }
                    Err(RecvError::Closed) => return None,
                    Err(RecvError::Lagged(dropped)) => {
                        super::super::log_info(
                            guard.state.quiet,
                            &format!(
                                "sse client lagged event={name} peer={} dropped={dropped}",
                                guard.peer
                            ),
                        );
                        Event::default().event("warning").data(
                            serde_json::json!({
                                "message": "client lagged; events dropped",
                                "dropped": dropped,
                                "peer": guard.peer,
                            })
                            .to_string(),
                        )
                    }
                };
                return Some((Ok(frame), (rx, shutdown, guard, project)));
            }
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Reserve a slot without exceeding the configured limit under concurrent requests.
#[allow(deprecated, reason = "Rust 1.94 does not have AtomicUsize::try_update")]
fn reserve_client_slot(
    state: &Arc<AppState>,
    peer: SocketAddr,
) -> Result<(), (StatusCode, String)> {
    if state
        .connected_clients
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            (current < state.max_clients).then(|| current + 1)
        })
        .is_err()
    {
        super::super::log_info(
            state.quiet,
            &format!("rejecting client; limit reached peer={peer}"),
        );
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "client limit reached".to_string(),
        ));
    }

    super::super::log_info(state.quiet, &format!("sse client connected peer={peer}"));
    Ok(())
}

fn acquire_client_guard(
    state: &Arc<AppState>,
    peer: SocketAddr,
) -> Result<ClientGuard, (StatusCode, String)> {
    reserve_client_slot(state, peer)?;
    Ok(ClientGuard {
        state: Arc::clone(state),
        peer,
    })
}
