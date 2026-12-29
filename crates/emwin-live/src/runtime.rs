use crate::config::{LiveConfigRequest, build_qbt_receiver_config, build_wxwire_receiver_config};
use crate::error::{LiveError, LiveResult};
use crate::ingest::{normalized_server_count, run_incident_event_relay_loop, run_ingest_loop};
use crate::persistence::{
    FilePersistenceRuntime, run_incident_cleanup_loop, shutdown_runtime,
    start_runtime_with_postgres,
};
use crate::product_processor::{ProductProcessorProducer, ProductProcessorRuntime};
use crate::shared::lock_unpoisoned;
use crate::types::{
    AppState, IncidentBroadcastEvent, LiveBroadcastEvent, LiveOptions, LiveStatsSnapshot,
    LiveTelemetry, ReceiverKind,
};
use emwin_protocol::ingest::{IngestConfig, IngestReceiver};
#[cfg(any(test, feature = "test-support"))]
use emwin_service::SourceKind;
use emwin_service::{
    ArchiveQueryService, ArchivedFeature, ArchivedIssue, ArchivedIssueListQuery, ArchivedPayload,
    ArchivedProductDetail, ArchivedProductSummary, CellAggregateQuery, CellAggregateResult,
    FacetAggregateQuery, FacetAggregateResult, FeatureListQuery, IncidentDetail, IncidentKey,
    IncidentListQuery, IncidentProductsQuery, IncidentSummary, PaginatedResponse, PersistenceStats,
    ProductListQuery, RetainedFile, ServiceError, ServiceResult, TimeseriesAggregateQuery,
    TimeseriesAggregateResult,
};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

enum RuntimeMode {
    IngestOnly,
    PersistenceOnly {
        persistence_runtime: FilePersistenceRuntime,
    },
    PersistenceWithArchive {
        cleanup: JoinHandle<LiveResult<()>>,
        incident_relay: JoinHandle<LiveResult<()>>,
        persistence_runtime: FilePersistenceRuntime,
    },
}

struct RuntimeTasks {
    ingest: JoinHandle<LiveResult<()>>,
    product_processor: ProductProcessorRuntime,
    mode: RuntimeMode,
}

struct LiveRuntimeInner {
    state: Arc<AppState>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Mutex<Option<RuntimeTasks>>,
}

#[derive(Clone)]
/// Public runtime handle for live ingest and archive serving.
pub struct LiveRuntime {
    inner: Arc<LiveRuntimeInner>,
}

impl LiveRuntime {
    /// Starts a live ingest runtime from normalized options.
    pub async fn start(options: LiveOptions) -> LiveResult<Self> {
        let LiveOptions {
            receiver,
            username,
            password,
            raw_servers,
            server_list_path,
            output_dir,
            post_process_archives,
            quiet,
            persistence_queue_capacity,
            postgres_database_url,
            max_db_connections,
            file_retention_secs,
            max_retained_files,
        } = options;

        if postgres_database_url.is_some() && output_dir.is_none() {
            return Err(LiveError::invalid_argument(
                "--persist-database-url requires --output-dir for blob storage",
            ));
        }

        // Retain the receiver-specific context for missing credential errors.
        let context = match receiver {
            ReceiverKind::Qbt => "server mode",
            ReceiverKind::Wxwire => "wxwire server mode",
        };
        // Normalize the selected receiver's options before allocating worker resources.
        let request = LiveConfigRequest {
            username: Some(username),
            password,
            raw_servers,
            server_list_path,
            idle_timeout_secs: 90,
            qbt_watchdog_timeout_secs: 20,
            username_context: context,
            password_context: context,
        };
        // Capture the initial QBT endpoint count before the receiver takes ownership.
        let (config, active_servers) = match receiver {
            ReceiverKind::Qbt => {
                // Apply QBT server-list and watchdog settings.
                let config = build_qbt_receiver_config(request)?;
                // Count each endpoint only once, as in the round-robin rotation.
                let count = normalized_server_count(&config.servers);
                (IngestConfig::Qbt(config), count)
            }
            ReceiverKind::Wxwire => (
                IngestConfig::WxWire(build_wxwire_receiver_config(request)?),
                0,
            ),
        };
        // Validate credentials synchronously but leave network setup to the ingest task.
        let ingest_receiver = IngestReceiver::build(config)?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let started_persistence = match output_dir {
            Some(path) => Some(
                start_runtime_with_postgres(
                    path,
                    persistence_queue_capacity,
                    postgres_database_url.as_deref(),
                    max_db_connections,
                    "emwin-live",
                )
                .await?,
            ),
            None => None,
        };
        let cleanup_sink = started_persistence
            .as_ref()
            .and_then(|started| started.postgres_sink.clone());
        let archive_sink = started_persistence
            .as_ref()
            .and_then(|started| started.postgres_sink.clone());
        let persistence_runtime = started_persistence.map(|started| started.runtime);
        let persistence_producer = persistence_runtime
            .as_ref()
            .map(|runtime| runtime.producer());

        let product_processor = ProductProcessorProducer::new(persistence_queue_capacity);
        let state = AppState::new(
            persistence_producer.clone(),
            product_processor.clone(),
            archive_sink.clone(),
            quiet,
            max_retained_files,
            file_retention_secs,
        );
        let product_processor_runtime = ProductProcessorRuntime::spawn(
            product_processor,
            Arc::clone(&state),
            post_process_archives,
            persistence_producer.clone(),
            shutdown_rx.clone(),
        );

        if let Some(postgres_sink) = archive_sink.as_ref() {
            match postgres_sink
                .expire_active_incidents(chrono::Utc::now())
                .await
            {
                Ok(result) if result.expired_count > 0 => {
                    tracing::info!(
                        backend = "database",
                        target = %postgres_sink.describe_target(),
                        expired_count = result.expired_count,
                        "expired stale incidents during startup"
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    {
                        let mut guard = lock_unpoisoned(&state.archive_last_error);
                        *guard = Some(err.to_string());
                    }
                    tracing::warn!(
                        backend = "database",
                        target = %postgres_sink.describe_target(),
                        stage = "incident_cleanup",
                        error = %err,
                        "startup incident cleanup skipped; will retry in background"
                    );
                }
            }
        }

        state
            .active_servers
            .store(active_servers, Ordering::Relaxed);
        // Both validated transports publish to the same product queue.
        let ingest = tokio::spawn(run_ingest_loop(
            ingest_receiver,
            Arc::clone(&state),
            shutdown_rx.clone(),
        ));
        let mode = match (cleanup_sink, archive_sink, persistence_runtime) {
            (Some(cleanup_sink), Some(archive_sink), Some(persistence_runtime)) => {
                RuntimeMode::PersistenceWithArchive {
                    cleanup: tokio::spawn(run_incident_cleanup_loop(
                        cleanup_sink,
                        shutdown_rx.clone(),
                    )),
                    incident_relay: tokio::spawn(run_incident_event_relay_loop(
                        archive_sink.subscribe_incident_changes(),
                        Arc::clone(&state),
                        shutdown_rx.clone(),
                    )),
                    persistence_runtime,
                }
            }
            (None, None, Some(persistence_runtime)) => RuntimeMode::PersistenceOnly {
                persistence_runtime,
            },
            (None, None, None) => RuntimeMode::IngestOnly,
            _ => {
                return Err(LiveError::runtime(
                    "invalid runtime state: archive services require persistence runtime"
                        .to_string(),
                ));
            }
        };

        Ok(Self {
            inner: Arc::new(LiveRuntimeInner {
                state,
                shutdown_tx,
                tasks: Mutex::new(Some(RuntimeTasks {
                    ingest,
                    product_processor: product_processor_runtime,
                    mode,
                })),
            }),
        })
    }

    /// Subscribes to live broadcast events.
    pub fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<LiveBroadcastEvent> {
        self.inner.state.event_tx.subscribe()
    }

    /// Subscribes to incident change broadcasts when archive support is enabled.
    pub fn subscribe_incident_changes(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<IncidentBroadcastEvent>> {
        self.inner
            .state
            .archive
            .as_ref()
            .map(|_| self.inner.state.incident_event_tx.subscribe())
    }

    /// Returns the current receiver telemetry snapshot.
    pub fn telemetry_snapshot(&self) -> LiveTelemetry {
        lock_unpoisoned(&self.inner.state.telemetry).clone()
    }

    /// Returns a live runtime snapshot for `/metrics` and diagnostics.
    pub fn stats_snapshot(&self) -> LiveStatsSnapshot {
        let state = &self.inner.state;
        // Snapshot each stage without nesting queue locks.
        let upstream = lock_unpoisoned(&state.upstream).clone();
        // Capture progress and counters together.
        let persistence = state
            .persistence
            .as_ref()
            .map(crate::persistence::FilePersistenceProducer::stats_snapshot);

        LiveStatsSnapshot {
            uptime_secs: state.started_at.elapsed().as_secs(),
            data_blocks_total: state.data_blocks_total.load(Ordering::Relaxed),
            active_servers: state.active_servers.load(Ordering::Relaxed),
            retained_files: lock_unpoisoned(&state.retained_files).len(),
            freshness: feed_freshness(
                upstream.as_ref(),
                state.product_processor.last_processed_at(),
                persistence.as_ref(),
                std::time::Instant::now(),
            ),
            upstream_endpoint: upstream.map(|session| session.endpoint),
            persistence: persistence.map(|stats| PersistenceStats {
                queue_len: stats.queue_len,
                queue_capacity: stats.queue_capacity,
                enqueued_total: stats.enqueued_total,
                evicted_total: stats.evicted_total,
                rejected_total: stats.rejected_total,
                unconfirmed_commit_total: stats.unconfirmed_commit_total,
                persisted_total: stats.persisted_total,
                failed_total: stats.failed_total,
                retry_exhausted_total: stats.retry_exhausted_total,
                stale_dropped_total: stats.stale_dropped_total,
            }),
            processing: state.product_processor.stats_snapshot(),
            extraction: lock_unpoisoned(&state.extraction_metrics).clone(),
        }
    }

    /// Returns the last archive error observed by the runtime.
    pub fn archive_last_error(&self) -> Option<String> {
        lock_unpoisoned(&self.inner.state.archive_last_error).clone()
    }

    /// Returns whether archive persistence is configured.
    pub fn archive_configured(&self) -> bool {
        self.inner.state.archive.is_some()
    }

    /// Returns the configured archive sink when one is available.
    pub fn alert_store(&self) -> Option<emwin_db::PostgresMetadataSink> {
        self.inner.state.archive.clone()
    }

    /// Returns the total number of archive errors observed.
    pub fn archive_errors_total(&self) -> u64 {
        self.inner
            .state
            .archive_errors_total
            .load(Ordering::Relaxed)
    }

    /// Returns the total number of archive pool timeout errors observed.
    pub fn archive_pool_timeouts_total(&self) -> u64 {
        self.inner
            .state
            .archive_pool_timeouts_total
            .load(Ordering::Relaxed)
    }

    /// Returns the currently retained completed files.
    pub fn list_retained_files(&self) -> Vec<emwin_service::CompletedFileMetadata> {
        lock_unpoisoned(&self.inner.state.retained_files).list()
    }

    /// Looks up one retained file by filename.
    pub fn get_retained_file(&self, filename: &str) -> Option<RetainedFile> {
        lock_unpoisoned(&self.inner.state.retained_files).get(filename)
    }

    /// Signals shutdown and waits for background tasks to stop.
    pub async fn shutdown(&self) -> LiveResult<()> {
        let mut guard = self.inner.tasks.lock().await;
        let Some(tasks) = guard.take() else {
            return Ok(());
        };

        let _ = self.inner.shutdown_tx.send(true);

        // Result::and evaluates each shutdown even after a failure and keeps the first error.
        let mut result = await_task(tasks.ingest, "ingest").await;
        result = result.and(tasks.product_processor.shutdown().await);
        // Join all auxiliary tasks before draining persistence.
        let persistence_runtime = match tasks.mode {
            RuntimeMode::IngestOnly => return result,
            RuntimeMode::PersistenceOnly {
                persistence_runtime,
            } => persistence_runtime,
            RuntimeMode::PersistenceWithArchive {
                cleanup,
                incident_relay,
                persistence_runtime,
            } => {
                result = result.and(await_task(cleanup, "cleanup").await);
                result = result.and(await_task(incident_relay, "incident relay").await);
                persistence_runtime
            }
        };
        shutdown_runtime(persistence_runtime, result).await
    }

    /// Returns the live state shared with the production event publishers.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn test_app_state(&self) -> Arc<AppState> {
        Arc::clone(&self.inner.state)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn from_test_state(
        retained_files: Vec<(String, Vec<u8>, u64, SourceKind)>,
        telemetry: crate::types::LiveTelemetry,
        archive: Option<emwin_db::PostgresMetadataSink>,
        persistence: Option<emwin_db::PersistenceProducer<emwin_db::CompletedFileMetadata>>,
        upstream_endpoint: Option<String>,
        active_servers: usize,
        archive_status: Option<(String, u64, u64)>,
    ) -> Self {
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);
        let product_processor = ProductProcessorProducer::stopped_for_tests(32);
        let state = AppState::new(persistence, product_processor, archive, true, 32, 60);
        {
            let mut retained = lock_unpoisoned(&state.retained_files);
            for (filename, data, timestamp_utc, origin) in retained_files {
                let origin = match origin {
                    SourceKind::Qbt => emwin_protocol::ingest::ProductOrigin::Qbt,
                    SourceKind::WxWire {
                        message_id,
                        subject,
                        delay_stamp_utc,
                    } => emwin_protocol::ingest::ProductOrigin::WxWire {
                        message_id,
                        subject,
                        delay_stamp_utc,
                    },
                    SourceKind::Unknown => {
                        panic!("LiveRuntime::new_for_tests requires a concrete source kind")
                    }
                };
                retained.insert(
                    filename,
                    data.into(),
                    timestamp_utc,
                    origin,
                    std::time::SystemTime::now(),
                );
            }
        }
        {
            let mut guard = lock_unpoisoned(&state.telemetry);
            *guard = telemetry;
        }
        {
            *lock_unpoisoned(&state.upstream) =
                upstream_endpoint.map(|endpoint| crate::types::Upstream {
                    endpoint,
                    connected_at: std::time::Instant::now(),
                    received_at: None,
                });
        }
        let (archive_last_error, archive_errors_total, archive_pool_timeouts_total) =
            match archive_status {
                Some((last_error, errors_total, pool_timeouts_total)) => {
                    (Some(last_error), errors_total, pool_timeouts_total)
                }
                None => (None, 0, 0),
            };
        {
            let mut guard = lock_unpoisoned(&state.archive_last_error);
            *guard = archive_last_error;
        }
        state
            .archive_errors_total
            .store(archive_errors_total, Ordering::Relaxed);
        state
            .archive_pool_timeouts_total
            .store(archive_pool_timeouts_total, Ordering::Relaxed);
        state
            .active_servers
            .store(active_servers, Ordering::Relaxed);

        Self {
            inner: Arc::new(LiveRuntimeInner {
                state,
                shutdown_tx,
                tasks: Mutex::new(None),
            }),
        }
    }

    /// Returns the archive query service when archive persistence is enabled.
    pub fn archive_query_service(&self) -> Option<Arc<dyn ArchiveQueryService>> {
        let archive = self.inner.state.archive.clone()?;
        Some(Arc::new(TrackedArchiveQueryService {
            state: Arc::clone(&self.inner.state),
            archive,
        }))
    }
}

fn map_service_error(err: emwin_db::PersistError) -> ServiceError {
    match err {
        emwin_db::PersistError::InvalidRequest(message) => ServiceError::InvalidRequest(message),
        emwin_db::PersistError::InvalidConfig(message) => ServiceError::InvalidConfig(message),
        emwin_db::PersistError::Io(io) => ServiceError::Io(io),
        other => ServiceError::Runtime(other.to_string()),
    }
}

fn record_archive_result<T>(
    state: &Arc<AppState>,
    result: Result<T, emwin_db::PersistError>,
) -> ServiceResult<T> {
    match result {
        Ok(value) => {
            let mut guard = lock_unpoisoned(&state.archive_last_error);
            *guard = None;
            Ok(value)
        }
        Err(err) => {
            let message = err.to_string();
            state.archive_errors_total.fetch_add(1, Ordering::Relaxed);
            if message.contains("pool timed out while waiting for an open connection") {
                state
                    .archive_pool_timeouts_total
                    .fetch_add(1, Ordering::Relaxed);
            }
            let mut guard = lock_unpoisoned(&state.archive_last_error);
            *guard = Some(message);
            Err(map_service_error(err))
        }
    }
}

#[derive(Clone)]
struct TrackedArchiveQueryService {
    state: Arc<AppState>,
    archive: emwin_db::PostgresMetadataSink,
}

impl ArchiveQueryService for TrackedArchiveQueryService {
    fn list_incidents(
        &self,
        query: IncidentListQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<PaginatedResponse<IncidentSummary>>>
    {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.list_incidents(query).await)
        })
    }

    /// Read official history and separate possible motion links at the cutoff.
    fn get_incident_context<'a>(
        &'a self,
        key: &'a IncidentKey,
        at: chrono::DateTime<chrono::Utc>,
    ) -> emwin_service::archive::BoxFuture<'a, ServiceResult<Option<emwin_service::IncidentContext>>>
    {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.get_incident_context(key, at).await,
            )
        })
    }

    fn get_incident<'a>(
        &'a self,
        key: &'a IncidentKey,
    ) -> emwin_service::archive::BoxFuture<'a, ServiceResult<Option<IncidentDetail>>> {
        Box::pin(
            async move { record_archive_result(&self.state, self.archive.get_incident(key).await) },
        )
    }

    fn list_incident_products<'a>(
        &'a self,
        key: &'a IncidentKey,
        query: IncidentProductsQuery,
    ) -> emwin_service::archive::BoxFuture<
        'a,
        ServiceResult<PaginatedResponse<ArchivedProductSummary>>,
    > {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.list_incident_products(key, query).await,
            )
        })
    }

    fn list_archived_products(
        &self,
        query: ProductListQuery,
    ) -> emwin_service::archive::BoxFuture<
        '_,
        ServiceResult<PaginatedResponse<ArchivedProductSummary>>,
    > {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.list_archived_products(query).await,
            )
        })
    }

    fn get_archived_product(
        &self,
        product_id: i64,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<Option<ArchivedProductDetail>>> {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.get_archived_product(product_id).await,
            )
        })
    }

    fn list_archived_issues(
        &self,
        query: ArchivedIssueListQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<PaginatedResponse<ArchivedIssue>>>
    {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.list_archived_issues(query).await)
        })
    }

    fn get_archived_issue(
        &self,
        issue_id: i64,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<Option<ArchivedIssue>>> {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.get_archived_issue(issue_id).await)
        })
    }

    fn read_archived_payload(
        &self,
        product_id: i64,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<Option<ArchivedPayload>>> {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.read_archived_payload(product_id).await,
            )
        })
    }

    fn list_archived_features(
        &self,
        query: FeatureListQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<PaginatedResponse<ArchivedFeature>>>
    {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.list_archived_features(query).await,
            )
        })
    }

    fn list_facet_aggregate(
        &self,
        query: FacetAggregateQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<FacetAggregateResult>> {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.list_facet_aggregate(query).await)
        })
    }

    fn list_timeseries_aggregate(
        &self,
        query: TimeseriesAggregateQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<TimeseriesAggregateResult>> {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.list_timeseries_aggregate(query).await,
            )
        })
    }

    /// Return the matching map features.
    fn list_situation_layer(
        &self,
        query: emwin_service::SituationLayerQuery,
    ) -> emwin_service::archive::BoxFuture<
        '_,
        emwin_service::ServiceResult<Vec<emwin_service::SituationFeature>>,
    > {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.list_situation_layer(query).await)
        })
    }

    /// Rank intersecting cells by operational activity.
    fn list_situation_hotspots(
        &self,
        query: emwin_service::SituationHotspotsQuery,
    ) -> emwin_service::archive::BoxFuture<
        '_,
        emwin_service::ServiceResult<Vec<emwin_service::SituationHotspot>>,
    > {
        Box::pin(async move {
            record_archive_result(
                &self.state,
                self.archive.list_situation_hotspots(query).await,
            )
        })
    }

    /// Summarize current and recent activity.
    fn get_situation_summary(
        &self,
        query: emwin_service::SituationSummaryQuery,
    ) -> emwin_service::archive::BoxFuture<
        '_,
        emwin_service::ServiceResult<emwin_service::SituationSummary>,
    > {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.get_situation_summary(query).await)
        })
    }

    /// Compare two instants under the same archive snapshot.
    fn get_point_context(
        &self,
        query: emwin_service::PointContextQuery,
    ) -> emwin_service::archive::BoxFuture<
        '_,
        emwin_service::ServiceResult<emwin_service::PointContext>,
    > {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.get_point_context(query).await)
        })
    }

    fn list_cell_aggregate(
        &self,
        query: CellAggregateQuery,
    ) -> emwin_service::archive::BoxFuture<'_, ServiceResult<CellAggregateResult>> {
        Box::pin(async move {
            record_archive_result(&self.state, self.archive.list_cell_aggregate(query).await)
        })
    }
}

/// Keep the worker's original error and add task context only to join failures.
async fn await_task(task: JoinHandle<LiveResult<()>>, name: &str) -> LiveResult<()> {
    task.await
        .map_err(|err| LiveError::runtime(format!("{name} task join failed: {err}")))?
}

/// Compute stage ages on one clock, ignoring completions from earlier connections.
fn feed_freshness(
    session: Option<&crate::types::Upstream>,
    processed: Option<std::time::Instant>,
    persistence: Option<&emwin_db::PersistenceStats>,
    now: std::time::Instant,
) -> emwin_service::FeedFreshness {
    // Null marks a stage with no observation in this session.
    let age = |time: Option<std::time::Instant>| {
        time.filter(|t| session.is_some_and(|s| *t >= s.connected_at))
            .map(|t| now.saturating_duration_since(t).as_secs())
    };
    // Missing stages contribute connection age until they make progress.
    let mut result = emwin_service::FeedFreshness {
        state: "disconnected".into(),
        received_ago_secs: age(session.and_then(|s| s.received_at)),
        processed_ago_secs: age(processed),
        persisted_ago_secs: age(persistence.and_then(|p| p.last_persisted_at)),
        persistence_enabled: persistence.is_some(),
    };
    if let Some(s) = session {
        // Treat disabled persistence as a stage with no delay.
        let stages = [
            result.received_ago_secs,
            result.processed_ago_secs,
            if persistence.is_some() {
                result.persisted_ago_secs
            } else {
                Some(0)
            },
        ];
        // Compare whole seconds at the specified boundaries.
        let elapsed = now.saturating_duration_since(s.connected_at).as_secs();
        result.state = match stages.map(|t| t.unwrap_or(elapsed)).into_iter().max() {
            Some(300..) => "stale",
            Some(90..) => "delayed",
            _ if stages.contains(&None) => "waiting",
            _ => "receiving",
        }
        .into();
    }
    result
}

// Config helpers and isolated queue tests miss workers started before validation
// and queued products lost when a failed ingest task short-circuits shutdown.
// Ingest-only shutdown cannot expose a blocked or detached persistence worker.
#[cfg(test)]
mod tests {
    #[test]
    fn feed_stages_expire_independently() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut session = crate::types::Upstream {
            endpoint: String::new(),
            connected_at: start,
            received_at: None,
        };
        let at = |s| start + Duration::from_secs(s);
        assert_eq!(
            super::feed_freshness(None, None, None, start).state,
            "disconnected"
        );
        assert_eq!(
            super::feed_freshness(Some(&session), None, None, start).state,
            "waiting"
        );
        for (seconds, expected) in [
            (89, "receiving"),
            (90, "delayed"),
            (299, "delayed"),
            (300, "stale"),
        ] {
            let now = at(seconds);
            for i in 0..3 {
                let mut times = [Some(now); 3];
                times[i] = Some(start);
                session.received_at = times[0];
                let stats = emwin_db::PersistenceStats {
                    last_persisted_at: times[2],
                    ..Default::default()
                };
                assert_eq!(
                    super::feed_freshness(Some(&session), times[1], Some(&stats), now).state,
                    expected
                );
            }
        }
        session.connected_at = at(301);
        let reset = super::feed_freshness(Some(&session), Some(start), None, at(601));
        assert_eq!(reset.state, "stale");
        assert_eq!(reset.processed_ago_secs, None);
        session.received_at = Some(at(602));
        assert_eq!(
            super::feed_freshness(Some(&session), Some(at(602)), None, at(602)).state,
            "receiving"
        );
    }
    use super::{
        AppState, LiveError, LiveOptions, LiveRuntime, LiveRuntimeInner, ProductProcessorProducer,
        ProductProcessorRuntime, ReceiverKind, RuntimeMode, RuntimeTasks,
    };
    use crate::product_processor::ProductWorkItem;
    use bytes::Bytes;
    use emwin_protocol::ingest::{IngestError, ProductOrigin};
    use std::sync::Arc;
    use std::time::SystemTime;
    use tokio::sync::{Mutex, watch};

    #[tokio::test]
    async fn rejects_blank_credentials_before_persistence_setup() {
        for (receiver, username, password) in [
            (ReceiverKind::Qbt, "  ", None),
            (ReceiverKind::Wxwire, " ", Some("password")),
            (ReceiverKind::Wxwire, "user", Some("\t")),
        ] {
            for output_dir in [None, Some(String::new())] {
                let result = LiveRuntime::start(LiveOptions {
                    receiver,
                    username: username.into(),
                    password: password.map(String::from),
                    raw_servers: Vec::new(),
                    server_list_path: None,
                    output_dir,
                    post_process_archives: false,
                    quiet: true,
                    persistence_queue_capacity: 1,
                    postgres_database_url: None,
                    max_db_connections: 1,
                    file_retention_secs: 60,
                    max_retained_files: 1,
                })
                .await;
                assert!(matches!(
                    (receiver, result),
                    (
                        ReceiverKind::Qbt,
                        Err(LiveError::Ingest(IngestError::Qbt(_)))
                    ) | (
                        ReceiverKind::Wxwire,
                        Err(LiveError::Ingest(IngestError::WxWire(_)))
                    )
                ));
            }
        }
    }

    fn failed_ingest_runtime(mode: RuntimeMode) -> (LiveRuntime, ProductProcessorProducer) {
        let persistence = match &mode {
            RuntimeMode::IngestOnly => None,
            RuntimeMode::PersistenceOnly {
                persistence_runtime,
            }
            | RuntimeMode::PersistenceWithArchive {
                persistence_runtime,
                ..
            } => Some(persistence_runtime.producer()),
        };
        let producer = ProductProcessorProducer::new(2);
        let state = AppState::new(None, producer.clone(), None, true, 2, 60);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ingest =
            tokio::spawn(async { Err(LiveError::Io(std::io::ErrorKind::BrokenPipe.into())) });
        let product_processor = ProductProcessorRuntime::spawn(
            producer.clone(),
            Arc::clone(&state),
            false,
            persistence,
            shutdown_rx,
        );
        let runtime = LiveRuntime {
            inner: Arc::new(LiveRuntimeInner {
                state,
                shutdown_tx,
                tasks: Mutex::new(Some(RuntimeTasks {
                    ingest,
                    product_processor,
                    mode,
                })),
            }),
        };
        (runtime, producer)
    }

    #[tokio::test(start_paused = true)]
    async fn failed_ingest_stops_blocked_persistence_before_returning() {
        use emwin_db::{
            BlobEntry, BlobWriter, NoopMetadataSink, PersistResult, PersistenceConfig, StoredBlob,
        };
        use futures::future::BoxFuture;
        use tokio::sync::mpsc;

        struct BlockedStorage(mpsc::Sender<()>);

        impl BlobWriter for BlockedStorage {
            fn write<'a>(&'a self, _: &'a BlobEntry) -> BoxFuture<'a, PersistResult<StoredBlob>> {
                Box::pin(async {
                    self.0.send(()).await.expect("signal pending write");
                    std::future::pending().await
                })
            }

            fn delete<'a>(&'a self, _: &'a StoredBlob) -> BoxFuture<'a, PersistResult<()>> {
                unreachable!()
            }
        }

        for archive in [false, true] {
            let (tx, mut writes) = mpsc::channel(1);
            let persistence_runtime = super::FilePersistenceRuntime::spawn(
                PersistenceConfig::new(1),
                BlockedStorage(tx),
                NoopMetadataSink,
            );
            let mode = if archive {
                RuntimeMode::PersistenceWithArchive {
                    cleanup: tokio::spawn(async { Ok(()) }),
                    incident_relay: tokio::spawn(async { Ok(()) }),
                    persistence_runtime,
                }
            } else {
                RuntimeMode::PersistenceOnly {
                    persistence_runtime,
                }
            };
            let (runtime, producer) = failed_ingest_runtime(mode);
            assert!(
                producer
                    .enqueue(ProductWorkItem::new(
                        "blocked.bin".into(),
                        Bytes::from_static(b"payload"),
                        SystemTime::UNIX_EPOCH,
                        ProductOrigin::Qbt,
                    ))
                    .accepted
            );
            writes.recv().await.expect("worker started write");
            let result =
                tokio::time::timeout(std::time::Duration::from_secs(2), runtime.shutdown())
                    .await
                    .expect("blocked persistence must not stall failed shutdown");
            assert!(
                matches!(result, Err(LiveError::Io(err)) if err.kind() == std::io::ErrorKind::BrokenPipe)
            );
            assert!(writes.is_closed(), "worker still owns storage");
        }
    }

    #[tokio::test]
    async fn failed_ingest_still_drains_queued_products() {
        let (runtime, producer) = failed_ingest_runtime(RuntimeMode::IngestOnly);
        for filename in ["one.bin", "two.bin"] {
            assert!(
                producer
                    .enqueue(ProductWorkItem::new(
                        filename.into(),
                        Bytes::from_static(b"payload"),
                        SystemTime::UNIX_EPOCH,
                        ProductOrigin::Qbt
                    ))
                    .accepted
            );
        }
        let result = runtime.shutdown().await;
        assert_eq!(producer.stats_snapshot().completed_total, 2);
        assert_eq!(
            runtime
                .get_retained_file("two.bin")
                .expect("retained product")
                .data,
            &b"payload"[..]
        );
        assert!(
            matches!(result, Err(LiveError::Io(err)) if err.kind() == std::io::ErrorKind::BrokenPipe)
        );
    }
}
