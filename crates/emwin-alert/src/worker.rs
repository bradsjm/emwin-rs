#![allow(missing_docs)]

use crate::error::{AlertError, AlertResult};
use chrono::{Duration as ChronoDuration, Utc};
use emwin_db::{AlertContactPointRecord, PostgresMetadataSink};
use emwin_service::{
    AlertContactPointConfig, AlertDeliveryAttempt, AlertEvent, AlertMatchCriteria, AlertRule,
    AlertSourceEvent, AlertSourceKind, FilterFactsV1, IncidentChange,
};
use hmac::{Hmac, Mac};
use minijinja::{Environment, context};
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use reqwest_retry::RetryTransientMiddleware;
use reqwest_retry::policies::ExponentialBackoff;
use sha2::Sha256;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone)]
pub struct AlertWorkerConfig {
    pub source_batch_size: i64,
    pub delivery_batch_size: i64,
    pub idle_poll_interval: Duration,
    pub stats_log_interval: Duration,
    pub source_claim_lease: Duration,
    pub delivery_claim_lease: Duration,
    pub http_timeout: Duration,
    pub max_delivery_attempts: i32,
    pub apprise_api_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AlertDispatchConfig {
    pub apprise_api_url: Option<String>,
    pub http_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct AlertDispatchOutcome {
    pub response_code: Option<i32>,
    pub response_excerpt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TestAlertNotification {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Default)]
pub struct AlertWorkerStats {
    pub source_events_claimed_total: AtomicU64,
    pub source_events_processed_total: AtomicU64,
    pub alert_events_created_total: AtomicU64,
    pub alert_matches_silenced_total: AtomicU64,
    pub alert_matches_cooldown_suppressed_total: AtomicU64,
    pub source_claim_lost_total: AtomicU64,
    pub delivery_attempts_claimed_total: AtomicU64,
    pub delivery_success_total: AtomicU64,
    pub delivery_retry_scheduled_total: AtomicU64,
    pub delivery_terminal_failure_total: AtomicU64,
    pub delivery_finalization_claim_lost_total: AtomicU64,
    pub delivery_missing_alert_event_total: AtomicU64,
    pub delivery_missing_contact_point_total: AtomicU64,
    pub delivery_disabled_contact_point_total: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AlertWorkerStatsSnapshot {
    pub source_events_claimed_total: u64,
    pub source_events_processed_total: u64,
    pub alert_events_created_total: u64,
    pub alert_matches_silenced_total: u64,
    pub alert_matches_cooldown_suppressed_total: u64,
    pub source_claim_lost_total: u64,
    pub delivery_attempts_claimed_total: u64,
    pub delivery_success_total: u64,
    pub delivery_retry_scheduled_total: u64,
    pub delivery_terminal_failure_total: u64,
    pub delivery_finalization_claim_lost_total: u64,
    pub delivery_missing_alert_event_total: u64,
    pub delivery_missing_contact_point_total: u64,
    pub delivery_disabled_contact_point_total: u64,
}

#[derive(Debug)]
enum DeliveryFailure {
    Retryable {
        response_code: Option<i32>,
        response_excerpt: Option<String>,
    },
    Terminal {
        response_code: Option<i32>,
        response_excerpt: Option<String>,
    },
}

impl Default for AlertWorkerConfig {
    fn default() -> Self {
        Self {
            source_batch_size: 32,
            delivery_batch_size: 32,
            idle_poll_interval: Duration::from_secs(2),
            stats_log_interval: Duration::from_secs(30),
            source_claim_lease: Duration::from_secs(300),
            delivery_claim_lease: Duration::from_secs(300),
            http_timeout: Duration::from_secs(30),
            max_delivery_attempts: 4,
            apprise_api_url: None,
        }
    }
}

impl AlertWorkerStats {
    pub fn snapshot(&self) -> AlertWorkerStatsSnapshot {
        AlertWorkerStatsSnapshot {
            source_events_claimed_total: self.source_events_claimed_total.load(Ordering::Relaxed),
            source_events_processed_total: self
                .source_events_processed_total
                .load(Ordering::Relaxed),
            alert_events_created_total: self.alert_events_created_total.load(Ordering::Relaxed),
            alert_matches_silenced_total: self.alert_matches_silenced_total.load(Ordering::Relaxed),
            alert_matches_cooldown_suppressed_total: self
                .alert_matches_cooldown_suppressed_total
                .load(Ordering::Relaxed),
            source_claim_lost_total: self.source_claim_lost_total.load(Ordering::Relaxed),
            delivery_attempts_claimed_total: self
                .delivery_attempts_claimed_total
                .load(Ordering::Relaxed),
            delivery_success_total: self.delivery_success_total.load(Ordering::Relaxed),
            delivery_retry_scheduled_total: self
                .delivery_retry_scheduled_total
                .load(Ordering::Relaxed),
            delivery_terminal_failure_total: self
                .delivery_terminal_failure_total
                .load(Ordering::Relaxed),
            delivery_finalization_claim_lost_total: self
                .delivery_finalization_claim_lost_total
                .load(Ordering::Relaxed),
            delivery_missing_alert_event_total: self
                .delivery_missing_alert_event_total
                .load(Ordering::Relaxed),
            delivery_missing_contact_point_total: self
                .delivery_missing_contact_point_total
                .load(Ordering::Relaxed),
            delivery_disabled_contact_point_total: self
                .delivery_disabled_contact_point_total
                .load(Ordering::Relaxed),
        }
    }
}

impl AlertWorkerStatsSnapshot {
    fn log(self, message: &'static str) {
        tracing::info!(
            source_events_claimed_total = self.source_events_claimed_total,
            source_events_processed_total = self.source_events_processed_total,
            alert_events_created_total = self.alert_events_created_total,
            alert_matches_silenced_total = self.alert_matches_silenced_total,
            alert_matches_cooldown_suppressed_total = self.alert_matches_cooldown_suppressed_total,
            source_claim_lost_total = self.source_claim_lost_total,
            delivery_attempts_claimed_total = self.delivery_attempts_claimed_total,
            delivery_success_total = self.delivery_success_total,
            delivery_retry_scheduled_total = self.delivery_retry_scheduled_total,
            delivery_terminal_failure_total = self.delivery_terminal_failure_total,
            delivery_finalization_claim_lost_total = self.delivery_finalization_claim_lost_total,
            delivery_missing_alert_event_total = self.delivery_missing_alert_event_total,
            delivery_missing_contact_point_total = self.delivery_missing_contact_point_total,
            delivery_disabled_contact_point_total = self.delivery_disabled_contact_point_total,
            "{message}"
        );
    }
}

pub async fn run_worker(
    sink: PostgresMetadataSink,
    config: AlertWorkerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) -> AlertResult<()> {
    if config.source_batch_size <= 0 || config.delivery_batch_size <= 0 {
        return Err(AlertError::InvalidConfig(
            "batch sizes must be positive".into(),
        ));
    }
    if config.max_delivery_attempts <= 0 {
        return Err(AlertError::InvalidConfig(
            "max delivery attempts must be positive".into(),
        ));
    }
    if config.source_claim_lease.is_zero()
        || config.delivery_claim_lease.is_zero()
        || config.http_timeout.is_zero()
    {
        return Err(AlertError::InvalidConfig(
            "claim leases and HTTP timeout must be positive".into(),
        ));
    }

    let client = build_client(config.http_timeout)?;
    let stats = AlertWorkerStats::default();
    let mut last_stats_log_at = Instant::now();

    // Report the first poll immediately and throttle even failed reports.
    let mut next_report = Instant::now();
    log_worker_started(&config);

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => break,
            result = async {
                if Instant::now()>=next_report {
                    next_report=Instant::now()+Duration::from_secs(30);
                    if let Err(error)=sink.record_alert_poll().await{
                        tracing::warn!(%error,"could not record alert worker poll; continuing queue processing");
                    }
                }
                run_once(&sink,&config,&client,&stats).await
            } => {
                if let Err(err) = result {
                    tracing::warn!(error = %err, "alert worker iteration failed");
                }
                maybe_log_stats(&stats, config.stats_log_interval, &mut last_stats_log_at);
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(config.idle_poll_interval) => {}
                }
            }
        }
    }

    stats.snapshot().log("alert worker stopped");
    Ok(())
}

fn maybe_log_stats(stats: &AlertWorkerStats, interval: Duration, last_logged_at: &mut Instant) {
    if interval.is_zero() || last_logged_at.elapsed() < interval {
        return;
    }

    stats.snapshot().log("alert worker stats snapshot");
    *last_logged_at = Instant::now();
}

fn log_worker_started(config: &AlertWorkerConfig) {
    tracing::info!(
        source_batch_size = config.source_batch_size,
        delivery_batch_size = config.delivery_batch_size,
        idle_poll_interval_secs = config.idle_poll_interval.as_secs(),
        stats_log_interval_secs = config.stats_log_interval.as_secs(),
        source_claim_lease_secs = config.source_claim_lease.as_secs(),
        delivery_claim_lease_secs = config.delivery_claim_lease.as_secs(),
        http_timeout_secs = config.http_timeout.as_secs(),
        max_delivery_attempts = config.max_delivery_attempts,
        apprise_enabled = config.apprise_api_url.is_some(),
        "alert worker started"
    );
}

pub async fn send_test_notification(
    contact_point: &AlertContactPointConfig,
    config: &AlertDispatchConfig,
    notification: &TestAlertNotification,
) -> AlertResult<AlertDispatchOutcome> {
    let client = build_test_client(config.http_timeout)?;
    deliver_test_notification(&client, config, contact_point, notification).await
}

/// Poll deliveries even when the source queue cannot be read.
async fn run_once(
    sink: &PostgresMetadataSink,
    config: &AlertWorkerConfig,
    client: &ClientWithMiddleware,
    stats: &AlertWorkerStats,
) -> AlertResult<()> {
    if let Err(error) = process_source_events(sink, config, stats).await {
        tracing::warn!(%error, "could not poll alert sources; retrying next poll");
    }
    process_delivery_attempts(sink, config, client, stats).await
}

/// Isolate evaluation failures to their individual source claims.
async fn process_source_events(
    sink: &PostgresMetadataSink,
    config: &AlertWorkerConfig,
    stats: &AlertWorkerStats,
) -> AlertResult<()> {
    // Recover prior rule decisions with the exact claim that owns this poll.
    let events = sink
        .claim_alert_sources_with_progress(
            config.source_batch_size,
            chrono_duration(config.source_claim_lease)?,
        )
        .await?;
    if events.is_empty() {
        return Ok(());
    }
    stats
        .source_events_claimed_total
        .fetch_add(events.len() as u64, Ordering::Relaxed);
    tracing::info!(
        claimed_source_events = events.len(),
        source_claim_lease_secs = config.source_claim_lease.as_secs(),
        "claimed alert source event batch"
    );

    let mut qbt_rules = None;
    let mut incident_rules = None;
    let env = Environment::new();
    // Reuse successful rule reads without coupling failures across source kinds.
    for (event, completed) in events {
        // Each source kind has its own rule cache for this poll.
        let rules = match event.source_kind {
            AlertSourceKind::ProductAvailable => &mut qbt_rules,
            AlertSourceKind::IncidentChange => &mut incident_rules,
        };
        if let Err(error) = process_source_event(sink, &event, &completed, rules, &env, stats).await
        {
            tracing::warn!(
                %error,
                source_event_id = event.id,
                source_kind = ?event.source_kind,
                source_claim_lease_secs = config.source_claim_lease.as_secs(),
                "could not process alert source; leaving it pending for lease recovery"
            );
        }
    }
    Ok(())
}

/// Finalize a source only after all applicable rules have been evaluated.
async fn process_source_event(
    sink: &PostgresMetadataSink,
    event: &AlertSourceEvent,
    completed: &[i64],
    cache: &mut Option<Vec<AlertRule>>,
    env: &Environment<'_>,
    stats: &AlertWorkerStats,
) -> AlertResult<()> {
    // Only the original owner can commit progress or finish the source.
    let Some(claimed_at) = event.claimed_at else {
        return Err(AlertError::InvalidConfig(format!(
            "claimed source event {} did not include claimed_at",
            event.id
        )));
    };
    // Read rules first so unused product blobs and silences are never fetched.
    let rules = match cache {
        Some(rules) => rules,
        None => cache.insert(sink.list_enabled_alert_rules(event.source_kind).await?),
    };
    // Bound future source times by admission and avoid decoding unused facts.
    let source_time = event.source_timestamp.min(event.created_at);
    // Preserve completed decisions and record expired IDs before loading facts.
    let (eligible, expired): (Vec<_>, Vec<_>) = rules
        .iter()
        .filter(|r| !completed.contains(&r.id))
        .partition(|r| {
            r.trigger_policy
                .is_current(r.activated_at, source_time, claimed_at)
        });
    if !expired.is_empty()
        && !sink
            .complete_alert_rules(
                event.id,
                claimed_at,
                &expired.iter().map(|r| r.id).collect::<Vec<_>>(),
            )
            .await?
    {
        log_source_claim_loss(event, stats);
        return Ok(());
    }
    if !eligible.is_empty() {
        // Product rules match the immutable facts stored with the event, not archive blobs.
        let facts = if event.source_kind == AlertSourceKind::ProductAvailable {
            Some(sink.product_filter_facts(event)?)
        } else {
            None
        };
        // Check the window at evaluation time on the same clock as cooldowns.
        let silences = sink.list_current_alert_silences().await?;
        // A bad rule must not starve later rules matching this same source.
        let mut failed = false;
        // Batch the rules that do not need a firing transaction.
        let mut skipped = Vec::new();
        for rule in eligible {
            match evaluate_rule(sink, event, rule, facts.as_ref(), &silences, env, stats).await {
                Ok(Evaluation::Skipped) => skipped.push(rule.id),
                Ok(Evaluation::Committed) => (),
                Ok(Evaluation::ClaimLost) => {
                    log_source_claim_loss(event, stats);
                    return Ok(());
                }
                Err(error) => {
                    failed = true;
                    tracing::warn!(%error, source_event_id = event.id, rule_id = rule.id,
                        "could not evaluate rule; leaving source pending for lease recovery");
                }
            }
        }
        if !skipped.is_empty()
            && !sink
                .complete_alert_rules(event.id, claimed_at, &skipped)
                .await?
        {
            log_source_claim_loss(event, stats);
            return Ok(());
        }
        if failed {
            return Ok(());
        }
    }
    if !sink
        .mark_alert_source_event_processed(event.id, claimed_at)
        .await?
    {
        log_source_claim_loss(event, stats);
    } else {
        stats
            .source_events_processed_total
            .fetch_add(1, Ordering::Relaxed);
    }

    Ok(())
}

/// Count stale progress writes and finalizations separately from successful evaluations.
fn log_source_claim_loss(event: &AlertSourceEvent, stats: &AlertWorkerStats) {
    // Stop evaluating this source once a newer claimant takes over.
    let source_claim_lost_total = stats
        .source_claim_lost_total
        .fetch_add(1, Ordering::Relaxed)
        + 1;
    tracing::warn!(
        source_event_id = event.id,
        source_kind = ?event.source_kind,
        source_id = %event.source_id,
        source_claim_lost_total,
        "stopped alert source evaluation because claim lease was lost"
    );
}

/// Tell the source loop whether it must persist this decision or stop processing.
enum Evaluation {
    /// Record a nonmatch or silence with the rest of the skipped rules.
    Skipped,
    /// A transaction already recorded this decision.
    Committed,
    /// A newer claim owns the source.
    ClaimLost,
}

/// Evaluate one unfinished rule independently.
async fn evaluate_rule(
    sink: &PostgresMetadataSink,
    event: &AlertSourceEvent,
    rule: &AlertRule,
    facts: Option<&FilterFactsV1>,
    silences: &[emwin_service::AlertSilence],
    env: &Environment<'_>,
    stats: &AlertWorkerStats,
) -> AlertResult<Evaluation> {
    if !event_matches_criteria(&rule.criteria, event, facts)? {
        return Ok(Evaluation::Skipped);
    }
    if let Some(silence_id) = matching_silence(event, facts, silences)? {
        stats
            .alert_matches_silenced_total
            .fetch_add(1, Ordering::Relaxed);
        log_silenced_match(event, rule, silence_id);
        return Ok(Evaluation::Skipped);
    }
    // Preserve the same idempotency key across source retries and identical replays.
    let delivery_key = build_delivery_key(rule, event)?;
    // PostgreSQL checks the claim and cooldown before asking for rendered fields.
    let Some(decision) = sink
        .fire_claimed_alert_rule(rule, event, &delivery_key, || {
            render_rule(env, rule, event)
                .map_err(|error| emwin_db::PersistError::InvalidRequest(error.to_string()))
        })
        .await?
    else {
        return Ok(Evaluation::ClaimLost);
    };
    if decision.cooldown_suppressed {
        stats
            .alert_matches_cooldown_suppressed_total
            .fetch_add(1, Ordering::Relaxed);
        log_cooldown_suppressed_match(event, rule, rule.trigger_policy.cooldown_secs);
    }
    if let Some(alert_event) = decision.event {
        stats
            .alert_events_created_total
            .fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            source_event_id = event.id,
            source_kind = ?event.source_kind,
            rule_id = rule.id,
            alert_event_id = alert_event.id,
            delivery_key = %delivery_key,
            "created alert event"
        );
    }
    Ok(Evaluation::Committed)
}

/// Claim and dispatch one attempt at a time up to the per-poll limit.
async fn process_delivery_attempts(
    sink: &PostgresMetadataSink,
    config: &AlertWorkerConfig,
    client: &ClientWithMiddleware,
    stats: &AlertWorkerStats,
) -> AlertResult<()> {
    // Convert the lease once, but acquire each token just before its own dispatch.
    let lease = chrono_duration(config.delivery_claim_lease)?;
    // Share transport settings, not claims, across the poll.
    let dispatch_config = AlertDispatchConfig {
        apprise_api_url: config.apprise_api_url.clone(),
        http_timeout: config.http_timeout,
    };

    for _ in 0..config.delivery_batch_size {
        // Include the database round trip in the budget to avoid relying on clock sync.
        let started = Instant::now();
        // Claim no waiting work while a previous notification is in flight.
        let Some(attempt) = sink.claim_due_delivery_attempts(1, lease).await?.pop() else {
            break;
        };
        stats
            .delivery_attempts_claimed_total
            .fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            delivery_attempt_id = attempt.id,
            delivery_claim_lease_secs = config.delivery_claim_lease.as_secs(),
            "claimed alert delivery attempt"
        );
        let Some(claimed_at) = attempt.claimed_at else {
            return Err(AlertError::InvalidConfig(format!(
                "claimed delivery attempt {} did not include claimed_at",
                attempt.id
            )));
        };
        let Some(event) = sink.get_alert_event(attempt.alert_event_id).await? else {
            stats
                .delivery_missing_alert_event_total
                .fetch_add(1, Ordering::Relaxed);
            log_missing_alert_event(
                attempt.id,
                attempt.alert_event_id,
                attempt.contact_point_id,
                attempt.attempt_no + 1,
            );
            let finalized = sink
                .mark_delivery_attempt_failed(
                    attempt.id,
                    claimed_at,
                    attempt.attempt_no + 1,
                    None,
                    Some("missing alert event"),
                )
                .await?;
            log_delivery_finalization_claim_loss(
                stats,
                finalized,
                attempt.id,
                attempt.alert_event_id,
                attempt.contact_point_id,
                attempt.attempt_no + 1,
                "missing alert event",
            );
            continue;
        };
        let Some(contact_point) = sink
            .get_alert_contact_point_record(attempt.contact_point_id)
            .await?
        else {
            stats
                .delivery_missing_contact_point_total
                .fetch_add(1, Ordering::Relaxed);
            log_missing_contact_point(
                attempt.id,
                event.id,
                attempt.contact_point_id,
                attempt.attempt_no + 1,
            );
            let finalized = sink
                .mark_delivery_attempt_failed(
                    attempt.id,
                    claimed_at,
                    attempt.attempt_no + 1,
                    None,
                    Some("missing contact point"),
                )
                .await?;
            log_delivery_finalization_claim_loss(
                stats,
                finalized,
                attempt.id,
                event.id,
                attempt.contact_point_id,
                attempt.attempt_no + 1,
                "missing contact point",
            );
            continue;
        };
        if !contact_point.enabled {
            stats
                .delivery_disabled_contact_point_total
                .fetch_add(1, Ordering::Relaxed);
            log_disabled_contact_point(
                attempt.id,
                event.id,
                &contact_point,
                attempt.attempt_no + 1,
            );
            let finalized = sink
                .mark_delivery_attempt_failed(
                    attempt.id,
                    claimed_at,
                    attempt.attempt_no + 1,
                    None,
                    Some("contact point disabled"),
                )
                .await?;
            log_delivery_finalization_claim_loss(
                stats,
                finalized,
                attempt.id,
                event.id,
                contact_point.id,
                attempt.attempt_no + 1,
                "contact point disabled",
            );
            continue;
        }

        // Slow metadata reads can outlive the claim or allow another owner to take it.
        if !sink
            .prepare_alert_delivery(attempt.id, claimed_at, lease)
            .await?
        {
            continue;
        }
        if started.elapsed() >= config.delivery_claim_lease {
            tracing::warn!(
                delivery_attempt_id = attempt.id,
                attempt_no = attempt.attempt_no + 1,
                "skipped dispatch because the delivery claim expired or changed; leaving it for recovery"
            );
            continue;
        }
        // Bound the request, not classification of a response already received.
        let result = deliver_attempt(
            client,
            &dispatch_config,
            &event,
            &contact_point,
            &attempt,
            started + config.delivery_claim_lease,
        )
        .await;
        match result {
            Ok(outcome) => {
                let finalized = sink
                    .mark_delivery_attempt_delivered(
                        attempt.id,
                        claimed_at,
                        attempt.attempt_no + 1,
                        outcome.response_code,
                        outcome.response_excerpt.as_deref(),
                    )
                    .await?;
                if finalized {
                    stats.delivery_success_total.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(
                        delivery_attempt_id = attempt.id,
                        alert_event_id = event.id,
                        contact_point_id = contact_point.id,
                        contact_point_kind = ?contact_point.config.kind(),
                        attempt_no = attempt.attempt_no + 1,
                        response_code = outcome.response_code,
                        "alert delivery succeeded"
                    );
                } else {
                    log_delivery_finalization_claim_loss(
                        stats,
                        finalized,
                        attempt.id,
                        event.id,
                        contact_point.id,
                        attempt.attempt_no + 1,
                        "delivery success",
                    );
                }
            }
            Err(DeliveryFailure::Retryable {
                response_code,
                response_excerpt,
            }) => {
                let next_attempt_no = attempt.attempt_no + 1;
                if next_attempt_no >= config.max_delivery_attempts {
                    stats
                        .delivery_terminal_failure_total
                        .fetch_add(1, Ordering::Relaxed);
                    log_delivery_retry_exhausted(
                        &attempt,
                        &event,
                        &contact_point,
                        config.max_delivery_attempts,
                        next_attempt_no,
                        response_code,
                        response_excerpt.as_deref(),
                    );
                    let finalized = sink
                        .mark_delivery_attempt_failed(
                            attempt.id,
                            claimed_at,
                            next_attempt_no,
                            response_code,
                            response_excerpt.as_deref(),
                        )
                        .await?;
                    log_delivery_finalization_claim_loss(
                        stats,
                        finalized,
                        attempt.id,
                        event.id,
                        contact_point.id,
                        next_attempt_no,
                        "delivery failure",
                    );
                } else {
                    // Use the queue clock so clock skew cannot consume the retry delay.
                    let retry_at = sink
                        .schedule_delivery_retry(
                            attempt.id,
                            claimed_at,
                            next_attempt_no,
                            ChronoDuration::seconds(backoff_seconds(next_attempt_no)),
                            response_code,
                            response_excerpt.as_deref(),
                        )
                        .await?;
                    // Report only retries that this worker successfully scheduled.
                    if let Some(next_retry_at) = retry_at {
                        stats
                            .delivery_retry_scheduled_total
                            .fetch_add(1, Ordering::Relaxed);
                        log_delivery_retry_scheduled(
                            &attempt,
                            &event,
                            &contact_point,
                            next_attempt_no,
                            next_retry_at,
                            response_code,
                            response_excerpt.as_deref(),
                        );
                    }
                    log_delivery_finalization_claim_loss(
                        stats,
                        retry_at.is_some(),
                        attempt.id,
                        event.id,
                        contact_point.id,
                        next_attempt_no,
                        "delivery retry scheduling",
                    );
                }
            }
            Err(DeliveryFailure::Terminal {
                response_code,
                response_excerpt,
            }) => {
                stats
                    .delivery_terminal_failure_total
                    .fetch_add(1, Ordering::Relaxed);
                log_delivery_terminal_failure(
                    &attempt,
                    &event,
                    &contact_point,
                    attempt.attempt_no + 1,
                    response_code,
                    response_excerpt.as_deref(),
                );
                let finalized = sink
                    .mark_delivery_attempt_failed(
                        attempt.id,
                        claimed_at,
                        attempt.attempt_no + 1,
                        response_code,
                        response_excerpt.as_deref(),
                    )
                    .await?;
                log_delivery_finalization_claim_loss(
                    stats,
                    finalized,
                    attempt.id,
                    event.id,
                    contact_point.id,
                    attempt.attempt_no + 1,
                    "delivery failure",
                );
            }
        }
    }

    Ok(())
}

/// Return the first active silence matching the event's immutable facts.
fn matching_silence(
    event: &AlertSourceEvent,
    facts: Option<&FilterFactsV1>,
    silences: &[emwin_service::AlertSilence],
) -> AlertResult<Option<i64>> {
    for silence in silences {
        if event_matches_criteria(&silence.criteria, event, facts)? {
            return Ok(Some(silence.id));
        }
    }
    Ok(None)
}

fn log_silenced_match(event: &AlertSourceEvent, rule: &AlertRule, silence_id: i64) {
    tracing::info!(
        source_event_id = event.id,
        source_kind = ?event.source_kind,
        source_id = %event.source_id,
        rule_id = rule.id,
        silence_id,
        "alert match suppressed by silence"
    );
}

fn log_cooldown_suppressed_match(event: &AlertSourceEvent, rule: &AlertRule, cooldown_secs: u64) {
    tracing::info!(
        source_event_id = event.id,
        source_kind = ?event.source_kind,
        source_id = %event.source_id,
        rule_id = rule.id,
        cooldown_secs,
        "alert match suppressed by cooldown"
    );
}

fn log_delivery_finalization_claim_loss(
    stats: &AlertWorkerStats,
    finalized: bool,
    delivery_attempt_id: i64,
    alert_event_id: i64,
    contact_point_id: i64,
    attempt_no: i32,
    outcome: &'static str,
) {
    if finalized {
        return;
    }

    let delivery_finalization_claim_lost_total = stats
        .delivery_finalization_claim_lost_total
        .fetch_add(1, Ordering::Relaxed)
        + 1;
    tracing::warn!(
        delivery_attempt_id,
        alert_event_id,
        contact_point_id,
        attempt_no,
        outcome,
        delivery_finalization_claim_lost_total,
        "skipped delivery finalization because claim lease was lost"
    );
}

fn log_missing_alert_event(
    delivery_attempt_id: i64,
    alert_event_id: i64,
    contact_point_id: i64,
    attempt_no: i32,
) {
    tracing::warn!(
        delivery_attempt_id,
        alert_event_id,
        contact_point_id,
        attempt_no,
        "delivery attempt missing alert event"
    );
}

fn log_missing_contact_point(
    delivery_attempt_id: i64,
    alert_event_id: i64,
    contact_point_id: i64,
    attempt_no: i32,
) {
    tracing::warn!(
        delivery_attempt_id,
        alert_event_id,
        contact_point_id,
        attempt_no,
        "delivery attempt missing contact point"
    );
}

fn log_disabled_contact_point(
    delivery_attempt_id: i64,
    alert_event_id: i64,
    contact_point: &AlertContactPointRecord,
    attempt_no: i32,
) {
    tracing::warn!(
        delivery_attempt_id,
        alert_event_id,
        contact_point_id = contact_point.id,
        contact_point_kind = ?contact_point.config.kind(),
        attempt_no,
        "delivery attempt skipped because contact point is disabled"
    );
}

/// Record retry metadata without logging the downstream response.
fn log_delivery_retry_scheduled(
    attempt: &AlertDeliveryAttempt,
    event: &AlertEvent,
    contact_point: &AlertContactPointRecord,
    next_attempt_no: i32,
    next_retry_at: chrono::DateTime<Utc>,
    response_code: Option<i32>,
    response_excerpt: Option<&str>,
) {
    tracing::warn!(
        delivery_attempt_id = attempt.id,
        alert_event_id = event.id,
        contact_point_id = contact_point.id,
        contact_point_kind = ?contact_point.config.kind(),
        attempt_no = attempt.attempt_no,
        next_attempt_no,
        next_retry_at = %next_retry_at,
        response_code,
        response_excerpt_bytes = response_excerpt.map(str::len),
        "alert delivery retry scheduled"
    );
}

/// Report exhausted retries without exposing the response or destination.
fn log_delivery_retry_exhausted(
    attempt: &AlertDeliveryAttempt,
    event: &AlertEvent,
    contact_point: &AlertContactPointRecord,
    max_delivery_attempts: i32,
    next_attempt_no: i32,
    response_code: Option<i32>,
    response_excerpt: Option<&str>,
) {
    tracing::warn!(
        delivery_attempt_id = attempt.id,
        alert_event_id = event.id,
        contact_point_id = contact_point.id,
        contact_point_kind = ?contact_point.config.kind(),
        attempt_no = attempt.attempt_no,
        next_attempt_no,
        max_delivery_attempts,
        response_code,
        response_excerpt_bytes = response_excerpt.map(str::len),
        "alert delivery retryable failure reached max attempts"
    );
}

/// Log permanent failures without including downstream content.
fn log_delivery_terminal_failure(
    attempt: &AlertDeliveryAttempt,
    event: &AlertEvent,
    contact_point: &AlertContactPointRecord,
    attempt_no: i32,
    response_code: Option<i32>,
    response_excerpt: Option<&str>,
) {
    tracing::warn!(
        delivery_attempt_id = attempt.id,
        alert_event_id = event.id,
        contact_point_id = contact_point.id,
        contact_point_kind = ?contact_point.config.kind(),
        attempt_no,
        response_code,
        response_excerpt_bytes = response_excerpt.map(str::len),
        "alert delivery failed"
    );
}

/// Match rule or silence criteria against event facts without archive reads.
fn event_matches_criteria(
    criteria: &AlertMatchCriteria,
    event: &AlertSourceEvent,
    product_facts: Option<&FilterFactsV1>,
) -> AlertResult<bool> {
    match criteria {
        AlertMatchCriteria::ProductAvailable(input) => {
            if event.source_kind != AlertSourceKind::ProductAvailable {
                return Ok(false);
            }
            let Some(facts) = product_facts else {
                return Err(emwin_db::PersistError::InvalidRequest(format!(
                    "product source event {} is missing filter_facts_v1; a fresh archive is required",
                    event.id
                ))
                .into());
            };
            let filter = emwin_service::FileEventFilter::try_from_input(input.as_ref())
                .map_err(|err| AlertError::InvalidConfig(err.message))?;
            Ok(filter.matches_facts(facts))
        }
        AlertMatchCriteria::IncidentChange(input) => {
            if event.source_kind != AlertSourceKind::IncidentChange {
                return Ok(false);
            }
            let change: IncidentChange = serde_json::from_value(event.payload.clone())?;
            Ok(incident_filter_matches(input.as_ref(), &change))
        }
    }
}

/// Compile both templates without rendering or exposing source text.
pub fn validate_template(template: &emwin_service::AlertTemplate) -> Result<(), String> {
    // Use the worker's standard MiniJinja environment.
    let env = Environment::new();
    for (field, text) in [("title", &template.title), ("body", &template.body)] {
        env.template_from_str(text)
            .map_err(|e| format!("invalid template.{field} syntax: {}", e.kind()))?;
    }
    Ok(())
}

fn render_rule(
    env: &Environment<'_>,
    rule: &AlertRule,
    event: &AlertSourceEvent,
) -> AlertResult<(String, String)> {
    let title = env.render_str(
        &rule.template.title,
        context! {
            source_event => event.payload.clone(),
            source_kind => serde_json::to_value(event.source_kind)?,
            rule_id => rule.id,
            rule_name => rule.name.clone(),
        },
    )?;
    let body = env.render_str(
        &rule.template.body,
        context! {
            source_event => event.payload.clone(),
            source_kind => serde_json::to_value(event.source_kind)?,
            rule_id => rule.id,
            rule_name => rule.name.clone(),
        },
    )?;
    Ok((title, body))
}

fn incident_filter_matches(
    input: &emwin_service::IncidentFilterInput,
    change: &IncidentChange,
) -> bool {
    matches_csv(
        input.action.as_deref(),
        incident_action_name(change.action),
        normalize_lower,
    ) && matches_csv(
        input.office.as_deref(),
        &change.incident.office,
        normalize_upper,
    ) && matches_csv(
        input.phenomena.as_deref(),
        &change.incident.phenomena,
        normalize_upper,
    ) && matches_csv(
        input.significance.as_deref(),
        &change.incident.significance,
        normalize_upper,
    ) && matches_csv(
        input.status.as_deref(),
        &change.incident.current_status,
        normalize_lower,
    ) && matches_i64_csv(input.etn.as_deref(), change.incident.etn)
}

fn incident_action_name(action: emwin_service::IncidentChangeAction) -> &'static str {
    match action {
        emwin_service::IncidentChangeAction::Created => "created",
        emwin_service::IncidentChangeAction::Updated => "updated",
    }
}

fn matches_csv(raw: Option<&str>, actual: &str, normalize: fn(&str) -> String) -> bool {
    match raw {
        Some(raw) => raw
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(normalize)
            .any(|candidate| candidate == normalize(actual)),
        None => true,
    }
}

fn matches_i64_csv(raw: Option<&str>, actual: i64) -> bool {
    match raw {
        Some(raw) => raw
            .split(',')
            .map(str::trim)
            .filter_map(|value| value.parse::<i64>().ok())
            .any(|candidate| candidate == actual),
        None => true,
    }
}

fn normalize_lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn normalize_upper(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

/// Build the stable delivery key for one rule and source event.
fn build_delivery_key(rule: &AlertRule, event: &AlertSourceEvent) -> AlertResult<String> {
    match event.source_kind {
        AlertSourceKind::ProductAvailable => {
            // Identical bytes deduplicate even when the transport changes. Generic parses can be identical for different bytes.
            let digest = event.payload["content_sha256"].as_str()
                .filter(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit()))
                .ok_or_else(||emwin_db::PersistError::InvalidRequest(format!("product source event {} lacks a valid content revision; a fresh archive is required",event.id)))?;
            Ok(format!(
                "{}:product_available:{}:{}:fire",
                rule.id, event.source_id, digest
            ))
        }
        AlertSourceKind::IncidentChange => Ok(format!(
            "{}:incident_change:{}:{}:fire",
            rule.id, event.source_id, event.id
        )),
    }
}

/// Dispatch one owned delivery and read only a bounded response prefix.
async fn deliver_attempt(
    client: &ClientWithMiddleware,
    config: &AlertDispatchConfig,
    event: &AlertEvent,
    contact_point: &AlertContactPointRecord,
    attempt: &AlertDeliveryAttempt,
    deadline: Instant,
) -> Result<AlertDispatchOutcome, DeliveryFailure> {
    // Both transports share one deadline and status classification path.
    let request = match &contact_point.config {
        AlertContactPointConfig::Webhook {
            url,
            authorization_header,
            signing_secret,
            timeout_secs,
        } => {
            let payload = serde_json::json!({
                "delivery_key": attempt.delivery_key,
                "alert_event_id": event.id,
                "contact_point_id": contact_point.id,
                "rule_id": event.rule_id,
                "source_event_id": event.source_event_id,
                "severity": event.severity,
                "title": event.title,
                "body": event.body,
                "payload": event.payload,
            });
            // The signature covers the exact serialized JSON body sent over the wire.
            let mut request = client
                .post(url)
                .header("X-Emwin-Alert-Id", event.id.to_string())
                .header("X-Emwin-Delivery-Key", &attempt.delivery_key)
                .header("X-Emwin-Contact-Point-Id", contact_point.id.to_string())
                .json(&payload);
            if let Some(header) = authorization_header {
                request = request.header("Authorization", header);
            }
            if let Some(secret) = signing_secret {
                let signature =
                    sign_payload(secret, &payload).map_err(|err| DeliveryFailure::Terminal {
                        response_code: None,
                        response_excerpt: Some(err.to_string()),
                    })?;
                request = request.header("X-Emwin-Signature", signature);
            }
            if let Some(timeout_secs) = timeout_secs {
                request = request.timeout(Duration::from_secs(*timeout_secs));
            }
            request
        }
        AlertContactPointConfig::Apprise { destination_url } => {
            let apprise_api_url =
                config
                    .apprise_api_url
                    .as_ref()
                    .ok_or_else(|| DeliveryFailure::Terminal {
                        response_code: None,
                        response_excerpt: Some(
                            AlertError::InvalidConfig(
                                "apprise_api_url is required for apprise contact points".into(),
                            )
                            .to_string(),
                        ),
                    })?;
            client
                .post(format!("{}/notify", apprise_api_url.trim_end_matches('/')))
                .json(&serde_json::json!({
                    "urls": destination_url,
                    "title": event.title,
                    "body": event.body,
                    "type": "info",
                }))
        }
    };
    // Include per-target timeout overrides in the lease.
    let response = tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => {
            return Err(DeliveryFailure::Retryable {
                response_code: None,
                response_excerpt: Some("Delivery lease expired before a response arrived".into()),
            });
        }
        result = request.send() => result.map_err(classify_transport_error)?,
    };
    classify_delivery_response(response, deadline).await
}

/// Reserve half the remaining lease for finalization even when the body stalls.
async fn classify_delivery_response(
    response: reqwest::Response,
    deadline: Instant,
) -> Result<AlertDispatchOutcome, DeliveryFailure> {
    // An optional audit excerpt cannot change the received status.
    let status = response.status();
    // A late response leaves no budget for waiting on body bytes.
    let budget = deadline.saturating_duration_since(Instant::now()) / 2;
    // A failed or timed-out read leaves the excerpt unset.
    let body = tokio::time::timeout(budget, response_excerpt(response))
        .await
        .unwrap_or_default();
    if status.is_success() {
        Ok(AlertDispatchOutcome {
            response_code: Some(i32::from(status.as_u16())),
            response_excerpt: body,
        })
    } else {
        Err(classify_response(status, body))
    }
}

/// Use the same bounded response handling for contact point tests.
async fn deliver_test_notification(
    client: &ClientWithMiddleware,
    config: &AlertDispatchConfig,
    contact_point: &AlertContactPointConfig,
    notification: &TestAlertNotification,
) -> AlertResult<AlertDispatchOutcome> {
    match contact_point {
        AlertContactPointConfig::Webhook {
            url,
            authorization_header,
            signing_secret,
            timeout_secs,
        } => {
            let payload = serde_json::json!({
                "event": "test",
                "title": notification.title,
                "body": notification.body,
            });
            let mut request = client.post(url).json(&payload);
            if let Some(header) = authorization_header {
                request = request.header("Authorization", header);
            }
            if let Some(secret) = signing_secret {
                request = request.header("X-Emwin-Signature", sign_payload(secret, &payload)?);
            }
            if let Some(timeout_secs) = timeout_secs {
                request = request.timeout(Duration::from_secs(*timeout_secs));
            }
            let response = request.send().await?;
            let status = response.status();
            // Test sends observe the same response limits as durable deliveries.
            let body = response_excerpt(response).await;
            if status.is_success() {
                Ok(AlertDispatchOutcome {
                    response_code: Some(i32::from(status.as_u16())),
                    response_excerpt: body,
                })
            } else {
                Err(AlertError::InvalidConfig(format!(
                    "test webhook delivery failed status={status}"
                )))
            }
        }
        AlertContactPointConfig::Apprise { destination_url } => {
            let apprise_api_url = config.apprise_api_url.as_ref().ok_or_else(|| {
                AlertError::InvalidConfig(
                    "apprise_api_url is required for apprise contact point tests".into(),
                )
            })?;
            let response = client
                .post(format!("{}/notify", apprise_api_url.trim_end_matches('/')))
                .json(&serde_json::json!({
                    "urls": destination_url,
                    "title": notification.title,
                    "body": notification.body,
                    "type": "info",
                }))
                .send()
                .await?;
            let status = response.status();
            // Test sends observe the same response limits as durable deliveries.
            let body = response_excerpt(response).await;
            if status.is_success() {
                Ok(AlertDispatchOutcome {
                    response_code: Some(i32::from(status.as_u16())),
                    response_excerpt: body,
                })
            } else {
                Err(AlertError::InvalidConfig(format!(
                    "test apprise delivery failed status={status}"
                )))
            }
        }
    }
}

/// Let the durable queue authorize each network attempt.
fn build_client(timeout: Duration) -> AlertResult<ClientWithMiddleware> {
    // Prevent transparent retries or redirects from bypassing eligibility checks.
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(ClientBuilder::new(client).build())
}

/// Preserve transient retries for interactive test notifications.
fn build_test_client(timeout: Duration) -> AlertResult<ClientWithMiddleware> {
    let retry_policy = ExponentialBackoff::builder().build_with_max_retries(3);
    Ok(
        ClientBuilder::new(reqwest::Client::builder().timeout(timeout).build()?)
            .with(RetryTransientMiddleware::new_with_policy(retry_policy))
            .build(),
    )
}

fn chrono_duration(value: Duration) -> AlertResult<chrono::Duration> {
    chrono::Duration::from_std(value)
        .map_err(|err| AlertError::InvalidConfig(format!("invalid duration: {err}")))
}

/// Keep nested middleware errors containing destination URLs out of the audit trail.
fn classify_transport_error(err: reqwest_middleware::Error) -> DeliveryFailure {
    DeliveryFailure::Retryable {
        response_code: None,
        response_excerpt: Some(match err {
            reqwest_middleware::Error::Reqwest(error) => error.without_url().to_string(),
            reqwest_middleware::Error::Middleware(_) => {
                "HTTP middleware could not complete the request".into()
            }
        }),
    }
}

/// Classify HTTP failures using the bounded excerpt from the response reader.
fn classify_response(
    status: reqwest::StatusCode,
    response_excerpt: Option<String>,
) -> DeliveryFailure {
    let response_code = Some(i32::from(status.as_u16()));
    if status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429) {
        DeliveryFailure::Retryable {
            response_code,
            response_excerpt,
        }
    } else {
        DeliveryFailure::Terminal {
            response_code,
            response_excerpt,
        }
    }
}

fn sign_payload(secret: &str, payload: &serde_json::Value) -> AlertResult<String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|err| AlertError::InvalidConfig(err.to_string()))?;
    mac.update(serde_json::to_string(payload)?.as_bytes());
    Ok(mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn backoff_seconds(attempt_no: i32) -> i64 {
    match attempt_no {
        0 | 1 => 5,
        2 => 15,
        3 => 45,
        _ => 90,
    }
}

/// Read at most four UTF-8 bytes per stored character, even for streaming replies.
async fn response_excerpt(mut response: reqwest::Response) -> Option<String> {
    // One Unicode scalar occupies at most four bytes in UTF-8.
    const CHARS: usize = 256;
    // Preserve partial code points across network chunks without buffering the body.
    let mut prefix = Vec::with_capacity(CHARS * 4);
    while prefix.len() < CHARS * 4 {
        // A failed body read does not change the received HTTP status.
        let Some(chunk) = response.chunk().await.ok()? else {
            break;
        };
        prefix.extend_from_slice(&chunk[..chunk.len().min(CHARS * 4 - prefix.len())]);
    }
    // PostgreSQL TEXT cannot represent a zero byte.
    Some(
        String::from_utf8_lossy(&prefix)
            .chars()
            .take(CHARS)
            .map(|ch| {
                if ch == '\0' {
                    char::REPLACEMENT_CHARACTER
                } else {
                    ch
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod postgres_tests;

#[cfg(test)]
mod tests {
    use super::{
        AlertContactPointConfig, AlertDispatchConfig, AlertWorkerConfig, AlertWorkerStats,
        TestAlertNotification, backoff_seconds, build_delivery_key, event_matches_criteria,
        log_cooldown_suppressed_match, log_delivery_finalization_claim_loss,
        log_delivery_retry_exhausted, log_delivery_retry_scheduled, log_delivery_terminal_failure,
        log_disabled_contact_point, log_missing_alert_event, log_missing_contact_point,
        log_silenced_match, log_worker_started, matching_silence, send_test_notification,
        sign_payload,
    };
    use chrono::Utc;
    use emwin_db::{AlertContactPointRecord, build_completed_file_metadata};
    use emwin_service::{
        AlertDeliveryAttempt, AlertDeliveryStatus, AlertEvent, AlertMatchCriteria, AlertRule,
        AlertRuleTarget, AlertSilence, AlertSourceEvent, AlertSourceKind, AlertTemplate,
        AlertTriggerPolicy, FileFilterInput, FilterFactsV1, SourceKind,
    };
    use std::io::Write;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tracing_subscriber::fmt::MakeWriter;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[derive(Clone, Debug, Default)]
    struct SharedLogBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedLogBuffer {
        fn contents(&self) -> String {
            String::from_utf8(
                self.0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone(),
            )
            .expect("logs should be utf-8")
        }
    }

    #[derive(Clone, Debug)]
    struct LogWriter(SharedLogBuffer);

    impl Write for LogWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedLogBuffer {
        type Writer = LogWriter;

        fn make_writer(&'a self) -> LogWriter {
            LogWriter(self.clone())
        }
    }

    fn capture_logs(action: impl FnOnce()) -> String {
        let buffer = SharedLogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(buffer.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        action();
        buffer.contents()
    }

    #[test]
    fn stats_snapshot_reports_all_observability_counters() {
        let stats = AlertWorkerStats::default();
        stats
            .source_events_claimed_total
            .store(2, Ordering::Relaxed);
        stats
            .source_events_processed_total
            .store(1, Ordering::Relaxed);
        stats.alert_events_created_total.store(3, Ordering::Relaxed);
        stats
            .alert_matches_silenced_total
            .store(4, Ordering::Relaxed);
        stats
            .alert_matches_cooldown_suppressed_total
            .store(5, Ordering::Relaxed);
        stats.source_claim_lost_total.store(6, Ordering::Relaxed);
        stats
            .delivery_attempts_claimed_total
            .store(7, Ordering::Relaxed);
        stats.delivery_success_total.store(8, Ordering::Relaxed);
        stats
            .delivery_retry_scheduled_total
            .store(9, Ordering::Relaxed);
        stats
            .delivery_terminal_failure_total
            .store(10, Ordering::Relaxed);
        stats
            .delivery_finalization_claim_lost_total
            .store(11, Ordering::Relaxed);
        stats
            .delivery_missing_alert_event_total
            .store(12, Ordering::Relaxed);
        stats
            .delivery_missing_contact_point_total
            .store(13, Ordering::Relaxed);
        stats
            .delivery_disabled_contact_point_total
            .store(14, Ordering::Relaxed);

        let snapshot = stats.snapshot();
        assert_eq!(snapshot.source_events_claimed_total, 2);
        assert_eq!(snapshot.source_events_processed_total, 1);
        assert_eq!(snapshot.alert_events_created_total, 3);
        assert_eq!(snapshot.alert_matches_silenced_total, 4);
        assert_eq!(snapshot.alert_matches_cooldown_suppressed_total, 5);
        assert_eq!(snapshot.source_claim_lost_total, 6);
        assert_eq!(snapshot.delivery_attempts_claimed_total, 7);
        assert_eq!(snapshot.delivery_success_total, 8);
        assert_eq!(snapshot.delivery_retry_scheduled_total, 9);
        assert_eq!(snapshot.delivery_terminal_failure_total, 10);
        assert_eq!(snapshot.delivery_finalization_claim_lost_total, 11);
        assert_eq!(snapshot.delivery_missing_alert_event_total, 12);
        assert_eq!(snapshot.delivery_missing_contact_point_total, 13);
        assert_eq!(snapshot.delivery_disabled_contact_point_total, 14);
    }

    #[test]
    fn startup_and_shutdown_logs_include_non_secret_fields() {
        let logs = capture_logs(|| {
            let config = AlertWorkerConfig {
                source_batch_size: 11,
                delivery_batch_size: 7,
                idle_poll_interval: Duration::from_secs(2),
                stats_log_interval: Duration::from_secs(30),
                source_claim_lease: Duration::from_secs(300),
                delivery_claim_lease: Duration::from_secs(120),
                http_timeout: Duration::from_secs(9),
                max_delivery_attempts: 4,
                apprise_api_url: Some("http://127.0.0.1:8000".to_string()),
            };
            log_worker_started(&config);

            let stats = AlertWorkerStats::default();
            stats.delivery_success_total.store(2, Ordering::Relaxed);
            stats.snapshot().log("alert worker stopped");
        });

        assert!(logs.contains("alert worker started"));
        assert!(logs.contains("source_batch_size=11"));
        assert!(logs.contains("delivery_batch_size=7"));
        assert!(logs.contains("apprise_enabled=true"));
        assert!(!logs.contains("http://127.0.0.1:8000"));
        assert!(logs.contains("alert worker stopped"));
        assert!(logs.contains("delivery_success_total=2"));
    }

    #[test]
    fn suppression_logs_distinguish_silence_and_cooldown() {
        let logs = capture_logs(|| {
            let rule = test_rule(7);
            let event = test_source_event(AlertSourceKind::IncidentChange, 10, "KOAX/FF/W/1");
            log_silenced_match(&event, &rule, 41);
            log_cooldown_suppressed_match(&event, &rule, 90);
        });

        assert!(logs.contains("alert match suppressed by silence"));
        assert!(logs.contains("silence_id=41"));
        assert!(logs.contains("alert match suppressed by cooldown"));
        assert!(logs.contains("cooldown_secs=90"));
    }

    #[test]
    fn delivery_finalization_claim_loss_log_includes_context() {
        let logs = capture_logs(|| {
            let stats = AlertWorkerStats::default();
            log_delivery_finalization_claim_loss(&stats, false, 9, 10, 11, 2, "delivery failure");
        });

        assert!(logs.contains("skipped delivery finalization because claim lease was lost"));
        assert!(logs.contains("delivery_attempt_id=9"));
        assert!(logs.contains("alert_event_id=10"));
        assert!(logs.contains("contact_point_id=11"));
        assert!(logs.contains("attempt_no=2"));
        assert!(logs.contains("outcome=\"delivery failure\""));
    }

    #[test]
    fn missing_or_disabled_delivery_target_logs_warning_context() {
        let logs = capture_logs(|| {
            log_missing_alert_event(1, 2, 3, 4);
            log_missing_contact_point(5, 6, 7, 8);
            log_disabled_contact_point(9, 10, &test_contact_point(false), 11);
        });

        assert!(logs.contains("delivery attempt missing alert event"));
        assert!(logs.contains("delivery attempt missing contact point"));
        assert!(logs.contains("delivery attempt skipped because contact point is disabled"));
        assert!(logs.contains("contact_point_kind=Webhook"));
    }

    // Status and retry context must survive without leaking even short bodies.
    #[test]
    fn delivery_retry_and_failure_logs_include_structured_fields() {
        let logs = capture_logs(|| {
            let attempt = test_delivery_attempt(17, 21, 34, 1);
            let event = test_alert_event(21, 7, 55);
            let contact_point = test_contact_point(true);
            let next_retry_at = Utc::now();

            log_delivery_retry_scheduled(
                &attempt,
                &event,
                &contact_point,
                2,
                next_retry_at,
                Some(429),
                Some("slow down"),
            );
            log_delivery_retry_exhausted(
                &attempt,
                &event,
                &contact_point,
                4,
                4,
                Some(503),
                Some("retry budget exhausted"),
            );
            log_delivery_terminal_failure(
                &attempt,
                &event,
                &contact_point,
                2,
                Some(400),
                Some("bad request"),
            );
        });

        assert!(logs.contains("next_attempt_no=2"));
        assert!(logs.contains("response_code=429"));
        assert!(logs.contains("max_delivery_attempts=4"));
        assert!(logs.contains("response_code=400"));
        for body in ["slow down", "retry budget exhausted", "bad request"] {
            assert!(!logs.contains(body));
        }
    }

    #[tokio::test]
    async fn webhook_test_send_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/hook"))
            .and(header("authorization", "Bearer secret"))
            .and(body_string_contains("emwin-rs test"))
            .respond_with(ResponseTemplate::new(204).set_body_string("ok"))
            .mount(&server)
            .await;

        let outcome = send_test_notification(
            &AlertContactPointConfig::Webhook {
                url: format!("{}/hook", server.uri()),
                authorization_header: Some("Bearer secret".to_string()),
                signing_secret: Some("signing-key".to_string()),
                timeout_secs: Some(5),
            },
            &AlertDispatchConfig {
                apprise_api_url: None,
                http_timeout: Duration::from_secs(30),
            },
            &TestAlertNotification {
                title: "emwin-rs test".to_string(),
                body: "test body".to_string(),
            },
        )
        .await
        .expect("test webhook send should succeed");

        assert_eq!(outcome.response_code, Some(204));
    }

    #[test]
    fn payload_signature_is_hex_encoded() {
        let signature = sign_payload("secret", &serde_json::json!({"k":"v"}))
            .expect("signature should be computed");
        assert_eq!(signature.len(), 64);
        assert!(signature.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn backoff_schedule_is_stable() {
        assert_eq!(backoff_seconds(1), 5);
        assert_eq!(backoff_seconds(2), 15);
        assert_eq!(backoff_seconds(3), 45);
        assert_eq!(backoff_seconds(4), 90);
    }

    #[test]
    fn delivery_key_uses_content_revision_and_ignores_transport() {
        let rule = test_rule(7);
        let mut event = test_source_event(AlertSourceKind::ProductAvailable, 10, "42");
        event.payload = serde_json::json!({
            "content_sha256": "ab".repeat(32),
            "origin": {"qbt": "receiver-a"},
        });
        let key = build_delivery_key(&rule, &event).expect("product key");
        let parts = key.split(':').collect::<Vec<_>>();
        assert_eq!(parts.len(), 5);
        assert_eq!(&parts[..3], ["7", "product_available", "42"]);
        assert_eq!(parts[3].len(), 64);
        assert!(parts[3].chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(parts[4], "fire");

        let mut replay = event.clone();
        replay.payload["origin"] = serde_json::json!({"qbt": "receiver-b"});
        replay.payload["transport"] = serde_json::json!("volatile");
        assert_eq!(build_delivery_key(&rule, &replay).expect("replay key"), key);

        let mut corrected = event;
        corrected.payload["content_sha256"] = serde_json::json!("cd".repeat(32));
        assert_ne!(
            build_delivery_key(&rule, &corrected).expect("corrected key"),
            key
        );
    }

    #[test]
    fn product_delivery_key_fails_closed_without_revision() {
        let rule = test_rule(7);
        let event = test_source_event(AlertSourceKind::ProductAvailable, 10, "42");

        let error = build_delivery_key(&rule, &event).expect_err("missing content revision");
        assert!(matches!(
            error,
            crate::AlertError::Db(emwin_db::PersistError::InvalidRequest(_))
        ));
        assert!(error.to_string().contains("fresh archive"));
    }

    #[test]
    fn delivery_key_includes_incident_source_event_id() {
        let rule = test_rule(7);
        let first = test_source_event(AlertSourceKind::IncidentChange, 10, "KOAX/FF/W/1:updated");
        let second = test_source_event(AlertSourceKind::IncidentChange, 11, "KOAX/FF/W/1:updated");

        assert_ne!(
            build_delivery_key(&rule, &first).expect("first key"),
            build_delivery_key(&rule, &second).expect("second key")
        );
        assert_eq!(
            build_delivery_key(&rule, &first).expect("first key"),
            "7:incident_change:KOAX/FF/W/1:updated:10:fire"
        );
    }

    #[test]
    fn product_rules_and_silences_match_event_facts() {
        let data = b"000\nWUUS53 KOAX 051200\nSVROAX\n\nSevere Thunderstorm Warning\nNational Weather Service Omaha/Valley NE\n1200 PM CST Wed Mar 5 2025\n\nNEC001-051300-\n/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\n\nLAT...LON 4143 9613 4145 9610\nTIME...MOT...LOC 1200Z 300DEG 25KT 4143 9613\n";
        let metadata =
            build_completed_file_metadata("SVROAX.TXT", 1_741_182_000, SourceKind::Qbt, data);
        let facts = FilterFactsV1::from(&metadata);
        let mut event = test_source_event(AlertSourceKind::ProductAvailable, 10, "42");
        event.payload = serde_json::json!({"filter_facts_v1": &facts});
        let criteria = AlertMatchCriteria::ProductAvailable(Box::new(FileFilterInput {
            vtec_phenomena: Some("SV".into()),
            state: Some("NE".into()),
            ..Default::default()
        }));

        assert!(
            event_matches_criteria(&criteria, &event, Some(&facts)).expect("facts should match")
        );
        let silence = AlertSilence {
            id: 55,
            criteria,
            starts_at: Utc::now(),
            ends_at: Utc::now(),
            reason: "worker-test-silence".into(),
            created_at: Utc::now(),
        };
        assert_eq!(
            matching_silence(&event, Some(&facts), &[silence]).expect("silence check"),
            Some(55)
        );
        let error = event_matches_criteria(
            &AlertMatchCriteria::ProductAvailable(Box::<FileFilterInput>::default()),
            &event,
            None,
        )
        .expect_err("missing facts should fail closed");
        assert!(error.to_string().contains("filter_facts_v1"));
        assert!(error.to_string().contains("fresh archive"));
    }

    #[tokio::test]
    async fn default_http_timeout_bounds_webhook_test_send() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/slow"))
            .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_millis(200)))
            .mount(&server)
            .await;

        let started = tokio::time::Instant::now();
        let result = send_test_notification(
            &AlertContactPointConfig::Webhook {
                url: format!("{}/slow", server.uri()),
                authorization_header: None,
                signing_secret: None,
                timeout_secs: None,
            },
            &AlertDispatchConfig {
                apprise_api_url: None,
                http_timeout: Duration::from_millis(20),
            },
            &TestAlertNotification {
                title: "timeout".to_string(),
                body: "timeout".to_string(),
            },
        )
        .await;

        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    fn test_rule(id: i64) -> AlertRule {
        let now = Utc::now();
        AlertRule {
            id,
            activated_at: now,
            name: "test rule".to_string(),
            enabled: true,
            criteria: AlertMatchCriteria::ProductAvailable(Box::<FileFilterInput>::default()),
            trigger_policy: AlertTriggerPolicy {
                max_age_secs: 900,
                cooldown_secs: 0,
                severity: None,
            },
            template: AlertTemplate {
                title: "title".to_string(),
                body: "body".to_string(),
            },
            targets: vec![AlertRuleTarget {
                contact_point_id: 1,
                position: 0,
            }],
            created_at: now,
            updated_at: now,
        }
    }

    fn test_source_event(
        source_kind: AlertSourceKind,
        id: i64,
        source_id: &str,
    ) -> AlertSourceEvent {
        let now = Utc::now();
        AlertSourceEvent {
            id,
            source_kind,
            source_id: source_id.to_string(),
            payload: serde_json::json!({}),
            source_timestamp: now,
            created_at: now,
            claimed_at: Some(now),
            processed_at: None,
        }
    }

    fn test_alert_event(id: i64, rule_id: i64, source_event_id: i64) -> AlertEvent {
        AlertEvent {
            id,
            rule_id,
            source_event_id,
            delivery_key: format!("{rule_id}:delivery"),
            severity: Some("warning".to_string()),
            title: "title".to_string(),
            body: "body".to_string(),
            payload: serde_json::json!({"kind":"test"}),
            created_at: Utc::now(),
        }
    }

    fn test_delivery_attempt(
        id: i64,
        alert_event_id: i64,
        contact_point_id: i64,
        attempt_no: i32,
    ) -> AlertDeliveryAttempt {
        let now = Utc::now();
        AlertDeliveryAttempt {
            id,
            alert_event_id,
            contact_point_id,
            delivery_key: format!("{alert_event_id}:{contact_point_id}"),
            attempt_no,
            status: AlertDeliveryStatus::InProgress,
            claimed_at: Some(now),
            next_retry_at: None,
            response_code: None,
            response_excerpt: None,
            delivered_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn test_contact_point(enabled: bool) -> AlertContactPointRecord {
        AlertContactPointRecord {
            id: 34,
            name: "webhook".to_string(),
            enabled,
            config: AlertContactPointConfig::Webhook {
                url: "https://example.invalid/hook".to_string(),
                authorization_header: Some("Bearer secret".to_string()),
                signing_secret: Some("signing-secret".to_string()),
                timeout_secs: Some(5),
            },
        }
    }
}
