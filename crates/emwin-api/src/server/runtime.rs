use super::server_http;
use super::types::{ApiServices, AppState, HttpServerOptions};
use crate::error::{ApiError, ApiResult};
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Runs the HTTP server until shutdown is requested or a fatal server error occurs.
pub async fn serve(options: HttpServerOptions, services: ApiServices) -> ApiResult<()> {
    let HttpServerOptions {
        bind,
        cors_origin,
        max_clients,
        stats_interval_secs,
        quiet,
        openapi_auth_token,
        alerting_apprise_api_url,
    } = options;

    if openapi_auth_token
        .as_deref()
        .is_some_and(|token| token.trim().is_empty())
    {
        return Err(ApiError::invalid_argument(
            "--openapi-auth-token must not be empty",
        ));
    }

    let bind_addr = SocketAddr::from_str(&bind)
        .map_err(|err| ApiError::invalid_argument(format!("invalid --bind value {bind}: {err}")))?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    // Share one live incident subscription source across all HTTP clients.
    let state = Arc::new(AppState {
        services: services.clone(),
        shutdown_rx: shutdown_rx.clone(),
        connected_clients: AtomicUsize::new(0),
        max_clients: max_clients.max(1),
        openapi_auth_token,
        alerting_apprise_api_url,
        quiet,
    });

    let cors = super::build_cors_layer(cors_origin)?;
    let app = server_http::build_router(Arc::clone(&state), cors);
    let listener = TcpListener::bind(bind_addr).await?;
    super::log_info(quiet, &format!("server listening addr={bind_addr}"));

    let stats_task = tokio::spawn(run_stats_loop(
        services.clone(),
        Arc::clone(&state),
        stats_interval_secs,
        shutdown_rx.clone(),
    ));

    let mut http_shutdown_rx = shutdown_rx.clone();
    let serve = async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = http_shutdown_rx.changed().await;
        })
        .await
    };
    tokio::pin!(serve);

    // Always signal the auxiliary tasks, even if installing the signal handler failed.
    let serve_result = tokio::select! {
        result = &mut serve => {
            let _ = shutdown_tx.send(true);
            result
        },
        signal = shutdown_signal() => {
            let _ = shutdown_tx.send(true);
            signal.and((&mut serve).await)
        }
    };

    // Evaluate each cleanup step before returning the first failure.
    serve_result
        .map_err(ApiError::from)
        .and(await_task(stats_task, "stats").await)
        .and(services.shutdown().await.map_err(ApiError::from))?;

    tracing::info!("server stopped");
    Ok(())
}

/// Wait for Ctrl-C or, on Unix, SIGTERM used by container stops.
async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // Container runtimes stop services with SIGTERM before forcing a kill.
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

async fn run_stats_loop(
    services: ApiServices,
    state: Arc<AppState>,
    stats_interval_secs: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) -> ApiResult<()> {
    if stats_interval_secs == 0 {
        let _ = shutdown_rx.changed().await;
        return Ok(());
    }

    let mut interval =
        tokio::time::interval(std::time::Duration::from_secs(stats_interval_secs.max(1)));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => break,
            _ = interval.tick() => {
                if state.quiet {
                    continue;
                }

                let snapshot = services.stats_snapshot();
                let connected_clients = state.connected_clients.load(Ordering::Relaxed);
                let processing = snapshot.processing;
                // Log cumulative decoder counters independently of archive availability.
                let quality=&snapshot.extraction.totals;
                tracing::info!(
                    parsed=quality.parsed,partial=quality.partial,unstructured=quality.unstructured,
                    unsupported=quality.unsupported,malformed=quality.malformed,unknown=quality.unknown,
                    products_with_issues_total=quality.products_with_issues_total,
                    issues_total=quality.issues_total,
                    source_contradictions_total=quality.source_contradictions_total,
                    parse_issues_total=quality.parse_issues_total,
                    metar_source_reports_total=quality.metar_source_reports_total,
                    metar_matched_reports_total=quality.metar_matched_reports_total,
                    metar_missing_reports_total=quality.metar_missing_reports_total,
                    missing_required_geometry_total=quality.missing_required_geometry_total,
                    unknown_ugc_identifiers_total=quality.unknown_ugc_identifiers_total,
                    unresolved_stations_total=quality.unresolved_stations_total,
                    "decoder quality since startup"
                );
                if let Some(persistence) = snapshot.persistence {
                    tracing::info!(
                        uptime_secs = snapshot.uptime_secs,
                        data_blocks_total = snapshot.data_blocks_total,
                        active_servers = snapshot.active_servers,
                        retained_files = snapshot.retained_files,
                        connected_clients,
                        upstream = snapshot.upstream_endpoint.as_deref().unwrap_or("disconnected"),
                        processing_queue_len = processing.queue_len,
                        processing_queue_capacity = processing.queue_capacity,
                        processing_enqueued_total = processing.enqueued_total,
                        processing_evicted_total = processing.evicted_total,
                        processing_completed_total = processing.completed_total,
                        processing_failed_total = processing.failed_total,
                        persistence_queue_len = persistence.queue_len,
                        persistence_queue_capacity = persistence.queue_capacity,
                        persistence_enqueued_total = persistence.enqueued_total,
                        persistence_evicted_total = persistence.evicted_total,
                        persistence_persisted_total = persistence.persisted_total,
                        persistence_failed_total = persistence.failed_total,
                        persistence_retry_exhausted_total = persistence.retry_exhausted_total,
                        persistence_stale_dropped_total = persistence.stale_dropped_total,
                        "server stats snapshot"
                    );
                } else {
                    tracing::info!(
                        uptime_secs = snapshot.uptime_secs,
                        data_blocks_total = snapshot.data_blocks_total,
                        active_servers = snapshot.active_servers,
                        retained_files = snapshot.retained_files,
                        connected_clients,
                        upstream = snapshot.upstream_endpoint.as_deref().unwrap_or("disconnected"),
                        processing_queue_len = processing.queue_len,
                        processing_queue_capacity = processing.queue_capacity,
                        processing_enqueued_total = processing.enqueued_total,
                        processing_evicted_total = processing.evicted_total,
                        processing_completed_total = processing.completed_total,
                        processing_failed_total = processing.failed_total,
                        "server stats snapshot"
                    );
                }
            }
        }
    }

    Ok(())
}
async fn await_task(task: tokio::task::JoinHandle<ApiResult<()>>, name: &str) -> ApiResult<()> {
    match task.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(ApiError::runtime(format!("{name} task failed: {err}"))),
        Err(err) => Err(ApiError::runtime(format!("{name} task join failed: {err}"))),
    }
}
