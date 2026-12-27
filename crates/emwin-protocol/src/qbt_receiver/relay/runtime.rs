//! QBT relay runtime implementation.
//!
//! This module implements the relay server that accepts downstream client connections
//! and forwards upstream QBT data. It handles client authentication, quality monitoring,
//! metrics logging, and graceful shutdown.

use super::auth::AuthParser;
use super::state::QbtRelayState;
use super::{QbtRelayConfig, QbtRelayError, QbtRelayResult};
use crate::qbt_receiver::client::connection::connect_with_timeout;
use crate::qbt_receiver::protocol::auth::{REAUTH_INTERVAL_SECS, build_logon_message, xor_ff};
use crate::qbt_receiver::protocol::server_list_wire::QbtServerListWireScanner;
use crate::runtime_support::lock_unpoisoned;
use bytes::Bytes;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, watch};
use tracing::{debug, error, info, warn};

const INITIAL_AUTH_TIMEOUT_SECS: u64 = 30;
const UPSTREAM_READ_BUFFER_BYTES: usize = 8192;
const UPSTREAM_CHANNEL_CAPACITY: usize = 4096;
const CLIENT_WRITER_QUEUE_CAPACITY: usize = 1024;
const QUALITY_RESUME_THRESHOLD: f64 = 0.97;

struct QueuedChunk {
    bytes: Bytes,
    _permit: OwnedSemaphorePermit,
}

/// Runs the QBT relay accept loop and supervisory tasks.
pub async fn run(
    config: QbtRelayConfig,
    state: Arc<QbtRelayState>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> QbtRelayResult<()> {
    let config = config.normalized();
    config.validate()?;

    info!(
        relay_bind = %config.bind_addr,
        max_clients = config.max_clients,
        auth_timeout_secs = config.auth_timeout.as_secs(),
        client_buffer_bytes = config.client_buffer_bytes,
        quality_window_secs = config.quality_window_secs,
        quality_pause_threshold = config.quality_pause_threshold,
        metrics_log_interval_secs = config.metrics_log_interval.as_secs(),
        upstream_server_count = config.upstream_servers.len(),
        "relay runtime starting"
    );

    let (upstream_tx, _) = broadcast::channel::<Bytes>(UPSTREAM_CHANNEL_CAPACITY);
    // Local shutdown stops every relay task on external shutdown or task failure.
    let (relay_shutdown_tx, relay_shutdown_rx) = watch::channel(*shutdown_rx.borrow());

    let upstream_state = Arc::clone(&state);
    let upstream_config = config.clone();
    let upstream_shutdown = relay_shutdown_rx.clone();
    let upstream_sender = upstream_tx.clone();
    let upstream_task = tokio::spawn(async move {
        run_upstream_loop(
            upstream_state,
            upstream_config,
            upstream_sender,
            upstream_shutdown,
        )
        .await;
    });

    let accept_state = Arc::clone(&state);
    let accept_config = config.clone();
    let accept_shutdown = relay_shutdown_rx.clone();
    let accept_shutdown_tx = relay_shutdown_tx.clone();
    // The accept task handle is mutably borrowed while waiting for shutdown.
    let mut accept_task = tokio::spawn(async move {
        run_accept_loop(
            accept_state,
            accept_config,
            upstream_tx,
            accept_shutdown_tx,
            accept_shutdown,
        )
        .await
    });

    let quality_state = Arc::clone(&state);
    let quality_config = config.clone();
    let quality_shutdown = relay_shutdown_rx.clone();
    let quality_task = tokio::spawn(async move {
        run_quality_monitor(quality_state, quality_config, quality_shutdown).await;
    });

    let metrics_log_state = Arc::clone(&state);
    let metrics_log_config = config;
    let metrics_log_shutdown = relay_shutdown_rx;
    let metrics_log_task = tokio::spawn(async move {
        run_metrics_logger(metrics_log_state, metrics_log_config, metrics_log_shutdown).await;
    });

    // Finish the accept loop so listener failure stops sibling tasks first.
    let accept_result = tokio::select! {
        result = &mut accept_task => result,
        _ = wait_for_shutdown(&mut shutdown_rx) => {
            let _ = relay_shutdown_tx.send(true);
            (&mut accept_task).await
        }
    };
    let _ = relay_shutdown_tx.send(true);

    // Keep the first failure after joining every stopped task.
    let mut first_error: Option<QbtRelayError> = None;
    match accept_result {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            error!(error = %err, "accept loop failed");
            first_error = Some(err);
        }
        Err(join_err) => {
            error!(error = %join_err, "accept task join failed");
            first_error = Some(QbtRelayError::TaskJoin(join_err.to_string()));
        }
    }
    for task in [upstream_task, quality_task, metrics_log_task] {
        if let Err(join_err) = task.await {
            error!(error = %join_err, "relay task join failed");
            first_error.get_or_insert_with(|| QbtRelayError::TaskJoin(join_err.to_string()));
        }
    }

    if let Some(err) = first_error {
        return Err(err);
    }
    info!("relay runtime stopped");
    Ok(())
}

/// Runs the metrics logging loop, periodically emitting relay statistics.
async fn run_metrics_logger(
    state: Arc<QbtRelayState>,
    config: QbtRelayConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut interval = tokio::time::interval(config.metrics_log_interval);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    interval.tick().await;

    while !*shutdown_rx.borrow() {
        tokio::select! {
            _ = shutdown_rx.changed() => return,
            _ = interval.tick() => {
                let rolling_quality = state.metrics.rolling_quality_milli.load(Ordering::Relaxed) as f64 / 1000.0;
                info!(
                    active_clients = state.metrics.downstream_active_clients.load(Ordering::Relaxed),
                    bytes_in_total = state.metrics.bytes_in_total.load(Ordering::Relaxed),
                    bytes_attempted_total = state.metrics.bytes_attempted_total.load(Ordering::Relaxed),
                    bytes_forwarded_total = state.metrics.bytes_forwarded_total.load(Ordering::Relaxed),
                    bytes_dropped_total = state.metrics.bytes_dropped_total.load(Ordering::Relaxed),
                    upstream_connection_attempts_total = state.metrics.upstream_connection_attempts_total.load(Ordering::Relaxed),
                    upstream_connection_success_total = state.metrics.upstream_connection_success_total.load(Ordering::Relaxed),
                    upstream_connection_fail_total = state.metrics.upstream_connection_fail_total.load(Ordering::Relaxed),
                    upstream_disconnect_total = state.metrics.upstream_disconnect_total.load(Ordering::Relaxed),
                    forwarding_paused = state.metrics.forwarding_paused.load(Ordering::Relaxed),
                    rolling_quality,
                    "relay metrics snapshot"
                );
            }
        }
    }
}

/// Runs the upstream connection loop, maintaining connection to QBT servers.
///
/// Connects to upstream servers in rotation, handles authentication,
/// and forwards received data to downstream clients.
async fn run_upstream_loop(
    state: Arc<QbtRelayState>,
    config: QbtRelayConfig,
    upstream_tx: broadcast::Sender<Bytes>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut server_index = 0usize;
    let mut scanner = QbtServerListWireScanner::default();
    let mut read_buf = vec![0u8; UPSTREAM_READ_BUFFER_BYTES];

    while !*shutdown_rx.borrow() {
        let endpoint = &config.upstream_servers[server_index % config.upstream_servers.len()];
        server_index = (server_index + 1) % config.upstream_servers.len();
        info!(endpoint = %format!("{}:{}", endpoint.0, endpoint.1), "connecting upstream");

        state
            .metrics
            .upstream_connection_attempts_total
            .fetch_add(1, Ordering::Relaxed);

        // Shutdown interrupts DNS lookup and TCP connection attempts.
        let connect = tokio::select! {
            _ = wait_for_shutdown(&mut shutdown_rx) => return,
            result = connect_with_timeout(endpoint.0.as_str(), endpoint.1, config.connect_timeout) => result,
        };

        let Ok(mut stream) = connect else {
            state
                .metrics
                .upstream_connection_fail_total
                .fetch_add(1, Ordering::Relaxed);
            warn!(
                endpoint = %format!("{}:{}", endpoint.0, endpoint.1),
                reconnect_delay_secs = config.reconnect_delay.as_secs(),
                "upstream connection failed"
            );
            tokio::select! {
                _ = tokio::time::sleep(config.reconnect_delay) => {}
                _ = shutdown_rx.changed() => {}
            }
            continue;
        };

        state
            .metrics
            .upstream_connection_success_total
            .fetch_add(1, Ordering::Relaxed);
        info!(endpoint = %format!("{}:{}", endpoint.0, endpoint.1), "upstream connected");

        let initial_auth = xor_ff(build_logon_message(&config.email).as_bytes());
        // Interrupt the initial write when the listener stops.
        let logon_result = tokio::select! {
            _ = wait_for_shutdown(&mut shutdown_rx) => return,
            result = stream.write_all(&initial_auth) => result,
        };
        if let Err(err) = logon_result {
            state
                .metrics
                .upstream_disconnect_total
                .fetch_add(1, Ordering::Relaxed);
            warn!(error = %err, "upstream disconnected while sending initial auth");
            continue;
        }

        let mut auth_interval = tokio::time::interval(Duration::from_secs(REAUTH_INTERVAL_SECS));
        auth_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        auth_interval.tick().await;

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    return;
                }
                _ = auth_interval.tick() => {
                    let auth = xor_ff(build_logon_message(&config.email).as_bytes());
                    // Stop even when the upstream server stops reading.
                    let reauth_result = tokio::select! {
                        _ = wait_for_shutdown(&mut shutdown_rx) => return,
                        result = stream.write_all(&auth) => result,
                    };
                    if let Err(err) = reauth_result {
                        state.metrics.upstream_disconnect_total.fetch_add(1, Ordering::Relaxed);
                        warn!(error = %err, "upstream disconnected during periodic re-auth");
                        break;
                    }
                }
                read = stream.read(&mut read_buf) => {
                    match read {
                        Ok(0) => {
                            state.metrics.upstream_disconnect_total.fetch_add(1, Ordering::Relaxed);
                            warn!("upstream closed connection");
                            break;
                        }
                        Ok(n) => {
                            let bytes = Bytes::copy_from_slice(&read_buf[..n]);
                            state.metrics.bytes_in_total.fetch_add(n as u64, Ordering::Relaxed);
                            if let Some(server_list_wire) = scanner.observe_wire_chunk(&bytes) {
                                state.set_latest_server_list_wire(server_list_wire);
                                info!("updated cached upstream server list frame");
                            }
                            let _ = upstream_tx.send(bytes);
                        }
                        Err(err) => {
                            state.metrics.upstream_disconnect_total.fetch_add(1, Ordering::Relaxed);
                            warn!(error = %err, "upstream read failed");
                            break;
                        }
                    }
                }
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(config.reconnect_delay) => {}
            _ = shutdown_rx.changed() => { return; }
        }
    }
}

/// Runs the TCP accept loop, accepting downstream client connections.
///
/// Accepts connections up to max_clients limit, handles capacity rejection,
/// and tracks client sessions until they stop.
async fn run_accept_loop(
    state: Arc<QbtRelayState>,
    config: QbtRelayConfig,
    upstream_tx: broadcast::Sender<Bytes>,
    shutdown_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> QbtRelayResult<()> {
    let listener = TcpListener::bind(config.bind_addr).await?;
    info!(listen_addr = %config.bind_addr, "downstream listener ready");

    // Tracks sessions so shutdown joins every client task before returning.
    let mut sessions = tokio::task::JoinSet::new();
    // Retains a listener failure after sessions have stopped and joined.
    let mut accept_result: QbtRelayResult<()> = Ok(());

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            _ = wait_for_shutdown(&mut shutdown_rx) => break,
            Some(joined) = sessions.join_next(), if !sessions.is_empty() => {
                if let Err(join_err) = joined {
                    warn!(error = %join_err, "downstream session task join failed");
                }
            }
            accept = listener.accept() => {
                let (stream, peer) = match accept {
                    Ok(accepted) => accepted,
                    Err(err) => {
                        error!(error = %err, "downstream listener accept failed");
                        accept_result = Err(QbtRelayError::Io(err));
                        break;
                    }
                };
                // Rust 1.94 still requires the unstable atomic_try_update feature for try_update.
                #[allow(deprecated)]
                if state.metrics.downstream_active_clients
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                        (current < config.max_clients as u64).then_some(current + 1)
                    })
                    .is_err()
                {
                    state.metrics.downstream_connections_rejected_over_capacity_total.fetch_add(1, Ordering::Relaxed);
                    warn!(peer = %peer, max_clients = config.max_clients, "rejecting downstream client over capacity");
                    let mut socket = stream;
                    let server_list = state.latest_server_list_wire();
                    tokio::select! {
                        _ = wait_for_shutdown(&mut shutdown_rx) => break,
                        _ = tokio::time::timeout(Duration::from_secs(1), async {
                            if let Err(err) = socket.write_all(&server_list).await {
                                debug!(peer = %peer, error = %err, "failed sending server list to rejected client");
                            }
                            if let Err(err) = socket.shutdown().await {
                                debug!(peer = %peer, error = %err, "failed shutting down rejected client socket");
                            }
                        }) => {}
                    }
                    continue;
                }

                state.metrics.downstream_connections_accepted_total.fetch_add(1, Ordering::Relaxed);
                let client_id = state.next_client_id.fetch_add(1, Ordering::Relaxed);
                info!(client_id, peer = %peer, "accepted downstream client");
                let client_state = Arc::clone(&state);
                let client_shutdown = shutdown_rx.clone();
                let client_rx = upstream_tx.subscribe();
                let client_config = config.clone();
                // Move the socket into one supervised session.
                let (reader, writer) = stream.into_split();
                sessions.spawn(async move {
                    let _ = run_client_session(client_state, client_config, client_id, (reader, writer), peer, client_rx, client_shutdown).await;
                });
            }
        }
    }

    let _ = shutdown_tx.send(true);
    while let Some(joined) = sessions.join_next().await {
        if let Err(join_err) = joined {
            warn!(error = %join_err, "downstream session task join failed");
        }
    }
    accept_result
}

/// Manages a single downstream client session.
///
/// Handles authentication, monitors for re-auth timeouts, and forwards
/// upstream data to the client. Polls the writer alongside session events.
async fn run_client_session<R, W>(
    state: Arc<QbtRelayState>,
    config: QbtRelayConfig,
    client_id: u64,
    socket: (R, W),
    peer: std::net::SocketAddr,
    mut upstream_rx: broadcast::Receiver<Bytes>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> QbtRelayResult<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Every disconnect path records its own reason.
    let disconnect_reason;
    let mut read_poll_timeouts = 0u64;
    let mut email = String::new();

    {
        // Drop both socket halves before returning the client's slot.
        let (mut reader, writer) = socket;
        // Holds queued bytes and their permits until the writer future drops them.
        let queue_permits = Arc::new(Semaphore::new(config.client_buffer_bytes));
        let (writer_tx, writer_rx) = mpsc::channel::<QueuedChunk>(CLIENT_WRITER_QUEUE_CAPACITY);

        let writer_state = Arc::clone(&state);
        // The pinned writer cancels immediately when the session disconnects.
        let writer_future = run_client_writer(writer_state, writer, writer_rx);
        tokio::pin!(writer_future);

        let mut auth_parser = AuthParser::default();
        let mut read_buf = vec![0u8; 2048];
        let connected_at = Instant::now();
        let mut last_auth = Instant::now();
        let mut is_authenticated = false;

        loop {
            if *shutdown_rx.borrow() {
                disconnect_reason = "shutdown";
                break;
            }

            if !is_authenticated
                && connected_at.elapsed() >= Duration::from_secs(INITIAL_AUTH_TIMEOUT_SECS)
            {
                state
                    .metrics
                    .downstream_disconnect_auth_timeout_total
                    .fetch_add(1, Ordering::Relaxed);
                disconnect_reason = "initial_auth_timeout";
                warn!(client_id, peer = %peer, timeout_secs = INITIAL_AUTH_TIMEOUT_SECS, "downstream client did not authenticate in time");
                break;
            }

            if is_authenticated && last_auth.elapsed() >= config.auth_timeout {
                state
                    .metrics
                    .downstream_disconnect_auth_timeout_total
                    .fetch_add(1, Ordering::Relaxed);
                disconnect_reason = "reauth_timeout";
                warn!(client_id, peer = %peer, auth_timeout_secs = config.auth_timeout.as_secs(), "downstream client re-auth timeout");
                break;
            }

            tokio::select! {
                _ = &mut writer_future => {
                    disconnect_reason = "writer_terminated";
                    break;
                }
                _ = wait_for_shutdown(&mut shutdown_rx) => {
                    disconnect_reason = "shutdown";
                    break;
                }
                read = tokio::time::timeout(Duration::from_secs(1), reader.read(&mut read_buf)) => {
                    match read {
                        Ok(Ok(0)) => {
                            disconnect_reason = "client_closed";
                            break;
                        }
                        Ok(Ok(n)) => {
                            if let Some(found) = auth_parser.consume(&read_buf[..n]) {
                                email = found;
                                last_auth = Instant::now();
                                is_authenticated = true;
                                let now_secs = unix_time_secs();
                                let mut clients = lock_unpoisoned(&state.clients);
                                clients.insert(client_id, super::state::QbtRelayClientMeta {
                                    email: email.clone(),
                                    peer: peer.to_string(),
                                    connected_at_unix_secs: now_secs,
                                    last_auth_unix_secs: now_secs,
                                });
                                info!(client_id, peer = %peer, user = %email, "downstream client authenticated");
                            }
                        }
                        Ok(Err(err)) => {
                            disconnect_reason = "client_read_error";
                            debug!(client_id, peer = %peer, error = %err, "downstream client read error");
                            break;
                        }
                        Err(_) => {
                            read_poll_timeouts = read_poll_timeouts.saturating_add(1);
                        }
                    }
                }
                recv = upstream_rx.recv(), if is_authenticated => {
                    match recv {
                        Ok(chunk) => {
                            if state.metrics.forwarding_paused.load(Ordering::Relaxed) {
                                continue;
                            }
                            let len = chunk.len() as u64;
                            state.add_attempted(len);

                            let permit = queue_permits
                                .clone()
                                .try_acquire_many_owned(chunk.len() as u32);
                            let Ok(permit) = permit else {
                                state.metrics.downstream_disconnect_slow_client_total.fetch_add(1, Ordering::Relaxed);
                                state.metrics.bytes_dropped_total.fetch_add(len, Ordering::Relaxed);
                                disconnect_reason = "slow_client_buffer_exceeded";
                                warn!(client_id, peer = %peer, queued_limit_bytes = config.client_buffer_bytes, dropped_bytes = len, "disconnecting slow downstream client");
                                break;
                            };

                            let queued = QueuedChunk { bytes: chunk, _permit: permit };
                            match writer_tx.try_send(queued) {
                                Ok(()) => {}
                                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                    disconnect_reason = "writer_channel_closed";
                                    debug!(client_id, peer = %peer, "downstream writer channel closed");
                                    break;
                                }
                                Err(tokio::sync::mpsc::error::TrySendError::Full(item)) => {
                                    state.metrics.downstream_disconnect_slow_client_total.fetch_add(1, Ordering::Relaxed);
                                    state.metrics.bytes_dropped_total.fetch_add(item.bytes.len() as u64, Ordering::Relaxed);
                                    disconnect_reason = "writer_queue_full";
                                    warn!(
                                        client_id,
                                        peer = %peer,
                                        queue_capacity = CLIENT_WRITER_QUEUE_CAPACITY,
                                        queued_limit_bytes = config.client_buffer_bytes,
                                        dropped_bytes = item.bytes.len(),
                                        "disconnecting slow downstream client due to writer queue saturation"
                                    );
                                    break;
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            state.metrics.downstream_disconnect_lagged_total.fetch_add(1, Ordering::Relaxed);
                            disconnect_reason = "broadcast_lagged";
                            warn!(client_id, peer = %peer, "downstream client lagged broadcast channel");
                            break;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            disconnect_reason = "upstream_channel_closed";
                            break;
                        }
                    }
                }
            }
        }
        // Leaving this scope drops the writer future, socket halves and queued permits.
    }

    let mut clients = lock_unpoisoned(&state.clients);
    clients.remove(&client_id);
    state
        .metrics
        .downstream_active_clients
        .fetch_sub(1, Ordering::Relaxed);

    info!(
        client_id,
        peer = %peer,
        user = %email,
        read_poll_timeouts,
        reason = disconnect_reason,
        "downstream client disconnected"
    );

    Ok(())
}

/// Writes queued chunks to a downstream client writer.
///
/// Consumes from the writer queue and sends data to the client.
/// Updates forwarded bytes metrics on success.
async fn run_client_writer<W>(
    state: Arc<QbtRelayState>,
    mut writer: W,
    mut rx: mpsc::Receiver<QueuedChunk>,
) where
    W: AsyncWrite + Unpin,
{
    while let Some(item) = rx.recv().await {
        let len = item.bytes.len() as u64;
        if let Err(err) = writer.write_all(&item.bytes).await {
            state
                .metrics
                .bytes_dropped_total
                .fetch_add(len, Ordering::Relaxed);
            debug!(dropped_bytes = len, error = %err, "downstream writer failed");
            break;
        }
        state.add_forwarded(len);
    }
}

/// Monitors forwarding quality and pauses/resumes based on quality ratio.
///
/// Tracks the ratio of forwarded vs attempted bytes over a rolling window.
/// Pauses forwarding when quality drops below threshold, resumes when
/// quality recovers.
async fn run_quality_monitor(
    state: Arc<QbtRelayState>,
    config: QbtRelayConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    while !*shutdown_rx.borrow() {
        tokio::select! {
            _ = shutdown_rx.changed() => return,
            _ = interval.tick() => {
                let ratio = {
                    let mut window = lock_unpoisoned(&state.quality_window);
                    window.rotate();
                    window.ratio()
                };
                let milli = (ratio * 1000.0).round() as u64;
                state.metrics.rolling_quality_milli.store(milli, Ordering::Relaxed);

                let currently_paused = state.metrics.forwarding_paused.load(Ordering::Relaxed);
                if !currently_paused && ratio < config.quality_pause_threshold {
                    state.metrics.forwarding_paused.store(true, Ordering::Relaxed);
                    state.metrics.forwarding_pause_events_total.fetch_add(1, Ordering::Relaxed);
                    warn!(quality_ratio = ratio, pause_threshold = config.quality_pause_threshold, "forwarding paused due to low receive quality");
                } else if currently_paused && ratio >= QUALITY_RESUME_THRESHOLD {
                    state.metrics.forwarding_paused.store(false, Ordering::Relaxed);
                    info!(quality_ratio = ratio, resume_threshold = QUALITY_RESUME_THRESHOLD, "forwarding resumed after quality recovery");
                }
            }
        }
    }
}

/// Waits until shutdown is requested or its sender is dropped.
async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    let _ = shutdown_rx.wait_for(|requested| *requested).await;
}

/// Returns the current Unix time in seconds.
fn unix_time_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

// A TCP peer may buffer enough data to hide a blocked write. Tiny duplex endpoints
// force pending writes and show whether disconnect and shutdown release the slot.
#[cfg(test)]
mod tests {
    use super::{
        Arc, AsyncRead, AsyncWrite, AsyncWriteExt, Bytes, Duration, Instant, Ordering,
        QbtRelayConfig, QbtRelayResult, QbtRelayState, broadcast, build_logon_message,
        lock_unpoisoned, run_client_session, watch, xor_ff,
    };

    fn test_config(client_buffer_bytes: usize) -> QbtRelayConfig {
        QbtRelayConfig {
            email: "relay@example.com".to_string(),
            upstream_servers: vec![("127.0.0.1".to_string(), 2211)],
            bind_addr: "127.0.0.1:0".parse().expect("valid socket"),
            max_clients: 1,
            auth_timeout: Duration::from_secs(30),
            client_buffer_bytes,
            reconnect_delay: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(1),
            quality_window_secs: 1,
            quality_pause_threshold: 0.95,
            metrics_log_interval: Duration::from_secs(1),
        }
    }

    fn test_state() -> Arc<QbtRelayState> {
        Arc::new(QbtRelayState::from_upstream_servers(
            &[("127.0.0.1".to_string(), 2211)],
            1,
        ))
    }

    async fn authenticate_test_client(
        state: &QbtRelayState,
        client_stream: &mut tokio::io::DuplexStream,
    ) {
        let logon = xor_ff(build_logon_message("slow@example.com").as_bytes());
        tokio::time::timeout(Duration::from_secs(1), client_stream.write_all(&logon))
            .await
            .expect("auth write timeout")
            .expect("auth write failed");
        let deadline = Instant::now() + Duration::from_secs(1);
        while !lock_unpoisoned(&state.clients).contains_key(&1) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for authentication"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn spawn_test_session<R, W>(
        state: Arc<QbtRelayState>,
        config: QbtRelayConfig,
        reader: R,
        writer: W,
        upstream_rx: broadcast::Receiver<Bytes>,
        shutdown_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<QbtRelayResult<()>>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let peer: std::net::SocketAddr = "127.0.0.1:12345".parse().expect("valid peer");
        tokio::spawn(async move {
            run_client_session(
                state,
                config,
                1,
                (reader, writer),
                peer,
                upstream_rx,
                shutdown_rx,
            )
            .await
        })
    }

    #[tokio::test]
    async fn blocked_writer_releases_capacity_after_overflow() {
        let config = test_config(64);
        let state = test_state();
        state
            .metrics
            .downstream_active_clients
            .store(1, Ordering::Relaxed);
        let (mut client_stream, server_reader) = tokio::io::duplex(64);
        let (server_writer, _unread_client) = tokio::io::duplex(8);
        let (upstream_tx, upstream_rx) = broadcast::channel::<Bytes>(8);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let session = spawn_test_session(
            Arc::clone(&state),
            config,
            server_reader,
            server_writer,
            upstream_rx,
            shutdown_rx,
        );

        authenticate_test_client(&state, &mut client_stream).await;
        for len in [32usize, 32, 1] {
            upstream_tx
                .send(Bytes::from(vec![0xAA; len]))
                .expect("send upstream chunk");
        }

        let result = tokio::time::timeout(Duration::from_secs(1), session)
            .await
            .expect("session should finish after overflow")
            .expect("session task join");
        result.expect("session result");
        assert_eq!(
            state
                .metrics
                .downstream_active_clients
                .load(Ordering::Relaxed),
            0
        );
        assert!(lock_unpoisoned(&state.clients).is_empty());
        assert_eq!(
            state
                .metrics
                .downstream_disconnect_slow_client_total
                .load(Ordering::Relaxed),
            1
        );
    }

    #[tokio::test]
    async fn shutdown_drops_blocked_writer_and_releases_capacity() {
        let config = test_config(64);
        let state = test_state();
        state
            .metrics
            .downstream_active_clients
            .store(1, Ordering::Relaxed);
        let (mut client_stream, server_reader) = tokio::io::duplex(64);
        let (server_writer, _unread_client) = tokio::io::duplex(8);
        let (upstream_tx, upstream_rx) = broadcast::channel::<Bytes>(8);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let session = spawn_test_session(
            Arc::clone(&state),
            config,
            server_reader,
            server_writer,
            upstream_rx,
            shutdown_rx,
        );

        authenticate_test_client(&state, &mut client_stream).await;
        upstream_tx
            .send(Bytes::from(vec![0xBB; 32]))
            .expect("send upstream chunk");
        let deadline = Instant::now() + Duration::from_secs(1);
        while state.metrics.bytes_attempted_total.load(Ordering::Relaxed) < 32 {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for chunk admission"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let _ = shutdown_tx.send(true);
        let result = tokio::time::timeout(Duration::from_secs(1), session)
            .await
            .expect("session should finish after shutdown")
            .expect("session task join");
        result.expect("session result");
        assert_eq!(
            state
                .metrics
                .downstream_active_clients
                .load(Ordering::Relaxed),
            0
        );
        assert!(lock_unpoisoned(&state.clients).is_empty());
    }

    #[tokio::test]
    async fn writer_termination_ends_session_and_releases_capacity() {
        let config = test_config(64);
        let state = test_state();
        state
            .metrics
            .downstream_active_clients
            .store(1, Ordering::Relaxed);
        let (mut client_stream, server_reader) = tokio::io::duplex(64);
        let (server_writer, failed_client) = tokio::io::duplex(64);
        drop(failed_client);
        let (upstream_tx, upstream_rx) = broadcast::channel::<Bytes>(8);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let session = spawn_test_session(
            Arc::clone(&state),
            config,
            server_reader,
            server_writer,
            upstream_rx,
            shutdown_rx,
        );

        authenticate_test_client(&state, &mut client_stream).await;
        upstream_tx
            .send(Bytes::from(vec![0xCC; 16]))
            .expect("send upstream chunk");

        let result = tokio::time::timeout(Duration::from_secs(1), session)
            .await
            .expect("session should finish after writer failure")
            .expect("session task join");
        result.expect("session result");
        assert_eq!(
            state
                .metrics
                .downstream_active_clients
                .load(Ordering::Relaxed),
            0
        );
        assert!(lock_unpoisoned(&state.clients).is_empty());
        assert_eq!(
            state.metrics.bytes_dropped_total.load(Ordering::Relaxed),
            16
        );
    }
}
