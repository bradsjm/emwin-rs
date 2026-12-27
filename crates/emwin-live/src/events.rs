use crate::types::{AppState, IncidentBroadcastEvent, LiveBroadcastEvent, LiveEventKind};
use emwin_service::IncidentChange;
use std::sync::Arc;

pub(crate) fn publish(state: &Arc<AppState>, kind: LiveEventKind) {
    let id = state
        .next_event_id
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _ = state.event_tx.send(LiveBroadcastEvent { id, kind });
}

/// Publish a change and assign its stream-local ID.
pub(crate) fn publish_incident_change(state: &Arc<AppState>, change: IncidentChange) {
    let id = state
        .next_incident_event_id
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _ = state
        .incident_event_tx
        .send(IncidentBroadcastEvent::Change {
            id,
            change: Box::new(change),
        });
}

/// Forward an upstream lag marker before the next change without assigning an ID.
pub(crate) fn publish_incident_lagged(state: &Arc<AppState>, dropped: u64) {
    let _ = state
        .incident_event_tx
        .send(IncidentBroadcastEvent::Lagged { dropped });
}
