#![allow(missing_docs)]

use crate::shared::lock_unpoisoned;
use crate::{LiveRuntime, LiveTelemetry, SourceKind};

#[derive(Default)]
pub struct LiveRuntimeTestBuilder {
    retained_files: Vec<(String, Vec<u8>, u64, SourceKind)>,
    telemetry: Option<LiveTelemetry>,
    archive: Option<emwin_db::PostgresMetadataSink>,
    persistence: Option<emwin_db::PersistenceProducer<emwin_db::CompletedFileMetadata>>,
    upstream_endpoint: Option<String>,
    active_servers: usize,
    archive_status: Option<(String, u64, u64)>,
    extraction_metrics: Option<emwin_service::live::ExtractionMetrics>,
}

impl LiveRuntimeTestBuilder {
    pub fn retained_files(
        mut self,
        retained_files: Vec<(String, Vec<u8>, u64, SourceKind)>,
    ) -> Self {
        self.retained_files = retained_files;
        self
    }

    pub fn telemetry(mut self, telemetry: LiveTelemetry) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    pub fn archive(mut self, archive: emwin_db::PostgresMetadataSink) -> Self {
        self.archive = Some(archive);
        self
    }

    pub fn persistence(
        mut self,
        persistence: emwin_db::PersistenceProducer<emwin_db::CompletedFileMetadata>,
    ) -> Self {
        self.persistence = Some(persistence);
        self
    }

    pub fn upstream_endpoint(mut self, upstream_endpoint: impl Into<String>) -> Self {
        self.upstream_endpoint = Some(upstream_endpoint.into());
        self
    }

    pub fn active_servers(mut self, active_servers: usize) -> Self {
        self.active_servers = active_servers;
        self
    }

    pub fn archive_status(
        mut self,
        last_error: impl Into<String>,
        errors_total: u64,
        pool_timeouts_total: u64,
    ) -> Self {
        self.archive_status = Some((last_error.into(), errors_total, pool_timeouts_total));
        self
    }

    pub fn extraction_metrics(
        mut self,
        extraction_metrics: emwin_service::live::ExtractionMetrics,
    ) -> Self {
        self.extraction_metrics = Some(extraction_metrics);
        self
    }

    pub fn build(self) -> LiveRuntime {
        let runtime = LiveRuntime::from_test_state(
            self.retained_files,
            self.telemetry.unwrap_or(LiveTelemetry::Unavailable),
            self.archive,
            self.persistence,
            self.upstream_endpoint,
            self.active_servers,
            self.archive_status,
        );
        if let Some(extraction_metrics) = self.extraction_metrics {
            *lock_unpoisoned(&runtime.test_app_state().extraction_metrics) = extraction_metrics;
        }
        runtime
    }
}

pub fn runtime() -> LiveRuntimeTestBuilder {
    LiveRuntimeTestBuilder::default()
}

/// Returns the live incident broadcast capacity used by test runtimes.
pub fn incident_broadcast_capacity() -> usize {
    crate::types::INCIDENT_EVENT_CHANNEL_CAPACITY
}

/// Publishes a test incident change through the runtime's live channel.
pub fn publish_incident_change(runtime: &LiveRuntime, change: emwin_service::IncidentChange) {
    // Use the production publisher so change IDs and fanout match live ingest.
    let state = runtime.test_app_state();
    crate::events::publish_incident_change(&state, change);
}

/// Run the production relay against a finite, intentionally overfilled source.
pub async fn relay_incidents(
    runtime: &LiveRuntime,
    rx: tokio::sync::broadcast::Receiver<emwin_service::IncidentChange>,
) {
    // Keep shutdown open until the test source closes.
    let (_tx, shutdown) = tokio::sync::watch::channel(false);
    crate::ingest::run_incident_event_relay_loop(rx, runtime.test_app_state(), shutdown)
        .await
        .expect("test incident source");
}

/// Publishes an upstream lag marker through the runtime's live channel.
pub fn publish_incident_lagged(runtime: &LiveRuntime, dropped: u64) {
    // Lag markers share the live channel without consuming a change ID.
    let state = runtime.test_app_state();
    crate::events::publish_incident_lagged(&state, dropped);
}
