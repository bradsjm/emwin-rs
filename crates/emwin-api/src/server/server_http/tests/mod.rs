use crate::server::types::{ApiServices, AppState, ArchiveIssuePayload, EventsQuery};
use emwin_service::{
    ArchivedIssue, IncidentChange, IncidentChangeAction, IncidentChangeTrigger, IncidentSummary,
};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use tokio::sync::watch;

mod alerting;
mod auth;
mod docs;
mod events_and_incidents;
mod files;
mod incident_streams;
mod metrics;
mod situation;
mod viewer;

fn build_state(
    max_clients: usize,
    live: emwin_live::LiveRuntime,
    token: Option<String>,
) -> Arc<AppState> {
    let (_, shutdown_rx) = watch::channel(false);
    Arc::new(AppState {
        services: ApiServices::from_live_runtime(live),
        shutdown_rx,
        connected_clients: AtomicUsize::new(0),
        max_clients,
        openapi_auth_token: token,
        alerting_apprise_api_url: None,
        quiet: true,
    })
}

fn test_state(max_clients: usize) -> Arc<AppState> {
    build_state(
        max_clients,
        emwin_live::test_support::runtime()
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .build(),
        None,
    )
}

fn test_state_with_auth(max_clients: usize, token: &str) -> Arc<AppState> {
    build_state(
        max_clients,
        emwin_live::test_support::runtime()
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .build(),
        Some(token.to_string()),
    )
}

fn test_state_with_archive(max_clients: usize) -> Arc<AppState> {
    build_state(
        max_clients,
        emwin_live::test_support::runtime()
            .telemetry(emwin_live::LiveTelemetry::Unavailable)
            .archive(emwin_db::PostgresMetadataSink::new(
                emwin_db::PostgresConfig::new("postgres://example.invalid/emwin"),
            ))
            .build(),
        None,
    )
}

fn empty_events_query() -> EventsQuery {
    EventsQuery {
        event: None,
        filename: None,
        source: None,
        pil: None,
        family: None,
        container: None,
        wmo_prefix: None,
        office: None,
        office_city: None,
        office_state: None,
        bbb_kind: None,
        cccc: None,
        ttaaii: None,
        afos: None,
        bbb: None,
        has_issues: None,
        issue_kind: None,
        issue_code: None,
        has_vtec: None,
        has_ugc: None,
        has_hvtec: None,
        has_latlon: None,
        has_time_mot_loc: None,
        has_wind_hail: None,
        state: None,
        county: None,
        zone: None,
        fire_zone: None,
        marine_zone: None,
        vtec_phenomena: None,
        vtec_significance: None,
        transmission: None,
        vtec_action: None,
        vtec_office: None,
        etn: None,
        hvtec_nwslid: None,
        hvtec_severity: None,
        hvtec_cause: None,
        hvtec_record: None,
        wind_hail_kind: None,
        lat: None,
        lon: None,
        distance_miles: None,
        min_lat: None,
        max_lat: None,
        min_lon: None,
        max_lon: None,
        min_wind_mph: None,
        min_hail_inches: None,
        min_size: None,
        max_size: None,
    }
}

fn incident_change_with_etn(etn: i64) -> IncidentChange {
    IncidentChange {
        change_facts_v1: Some(emwin_service::ChangeFacts {
            reasons: [emwin_service::ChangeReason::Created].into(),
            first_observation: Some(emwin_service::FirstObservation::NewIssuance),
            ..Default::default()
        }),
        action: IncidentChangeAction::Created,
        trigger: IncidentChangeTrigger::Persist,
        incident: IncidentSummary {
            emergency: None,
            damage_threat: None,
            cyclone: None,
            office: "KOAX".to_string(),
            phenomena: "FF".to_string(),
            significance: "W".to_string(),
            etn,
            event_year: 2025,
            current_status: "active".to_string(),
            latest_vtec_action: "NEW".to_string(),
            issued_at: chrono::Utc::now(),
            start_utc: None,
            end_utc: None,
            last_updated_at: chrono::Utc::now(),
            first_product_id: 10,
            latest_product_id: 10,
            latest_product_timestamp_utc: chrono::Utc::now(),
        },
    }
}

fn incident_change() -> IncidentChange {
    incident_change_with_etn(2001)
}

fn archive_issue_payload() -> ArchiveIssuePayload {
    ArchiveIssuePayload::from_issue(ArchivedIssue {
        id: 7,
        product_id: 42,
        kind: "text_product_parse".to_string(),
        code: "invalid_wmo_header".to_string(),
        message: "failed to parse WMO header".to_string(),
        line: Some("INVALID HEADER".to_string()),
    })
}
