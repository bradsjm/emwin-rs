//! A single bounded in-flight claim, independent of ingest and alert leases.

use crate::{
    EnrichmentError, JevClient,
    client::{MODEL, Requests},
    lsr,
};
use chrono::{DateTime, Utc};
use emwin_db::{EnrichmentClaim, EnrichmentFailure, EnrichmentResult, PostgresMetadataSink};
use serde_json::Value;
use std::{collections::BTreeMap, time::Duration};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};
use tracing::{info, warn};

/// Limit discovery to exactly one operator-selected family.
#[derive(Clone, Copy)]
pub enum Family {
    /// Individual Local Storm Reports.
    Lsr,
    /// Supported operational warning segments.
    Warning,
}

/// Capture cumulative cost and outcome counts without retaining subjects.
#[derive(Default)]
struct Stats {
    /// Subjects reserved, including retries.
    claims: u64,
    /// Provider calls excluding authentication.
    requests: u64,
    /// Total input usage.
    input: u64,
    /// Total answer usage.
    output: u64,
    /// Fenced successes.
    complete: u64,
    /// Unknown answers in completed results.
    abstentions: u64,
    /// Subjects deferred.
    retries: u64,
    /// Permanent or configuration failures.
    failures: u64,
}

impl Stats {
    /// Show trial totals and periodic progress for continuous runs.
    fn report(&self) {
        info!(
            claims = self.claims,
            requests = self.requests,
            input_tokens = self.input,
            output_tokens = self.output,
            completions = self.complete,
            abstentions = self.abstentions,
            retries = self.retries,
            failures = self.failures,
            "enrichment totals"
        );
    }
}

/// Return the durable disposition and whether the worker must stop.
fn disposition(error: &EnrichmentError, attempt: i32) -> (EnrichmentFailure, bool) {
    use EnrichmentError as E;
    use EnrichmentFailure::{Failed, Retry};
    // Use a bounded, non-sensitive reason even for transport and storage errors.
    let (code, delay) = match error {
        E::ModelMismatch => return (Retry("model_mismatch", 0), true),
        E::Http(s, _) if matches!(s.as_u16(), 401..=404) => {
            return (Retry("provider_access", 0), true);
        }
        E::Http(s, delay) if matches!(s.as_u16(), 408 | 429 | 500..=599) => {
            ("provider_retry", delay.unwrap_or(0))
        }
        E::Transport(_) | E::Timeout => ("request_timeout_or_transport", 0),
        E::Payload => ("payload_unavailable", 0),
        E::Invalid(_) => return (Failed("invalid_response"), false),
        _ => return (Failed("request_rejected"), false),
    };
    // Only three additional attempts are allowed after a transient failure.
    let backoff = match attempt {
        1 => 5,
        2 => 30,
        3 => 120,
        _ => return (Failed(code), false),
    };
    (
        Retry(code, backoff.max(u32::try_from(delay).unwrap_or(u32::MAX))),
        false,
    )
}

/// Classify one source without changing the canonical product or incident history.
async fn classify(
    sink: &PostgresMetadataSink,
    client: &JevClient,
    c: &EnrichmentClaim,
    requests: &mut Requests,
) -> Result<Value, EnrichmentError> {
    if c.profile == "lsr-v1" {
        return lsr::classify_report(client, &c.subject, requests)
            .await?
            .ok_or(EnrichmentError::Skip("empty_remark"));
    }
    // Only verified, single-event prose reaches the warning classifier.
    let (meta, text) = crate::warning::source(sink, c).await?;
    crate::warning::classify_segment(client, &c.profile, &meta, &text, requests).await
}

/// Resume from committed source rows, never from a volatile high-water mark.
pub async fn run_worker(
    sink: PostgresMetadataSink,
    client: JevClient,
    family: Family,
    since: DateTime<Utc>,
    limit: Option<u64>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), EnrichmentError> {
    // Restrict claims to this exact revision.
    let packs = match family {
        Family::Lsr => BTreeMap::from([("lsr-v1".into(), lsr::revision()?)]),
        Family::Warning => crate::warning::revisions()?,
    };
    // Count claims, not successes, against the trial limit.
    let mut stats = Stats::default();
    while !*shutdown.borrow() && limit.is_none_or(|limit| stats.claims < limit) {
        // No archive transaction spans the external calls.
        let Some(c) = sink.claim_enrichment(since, MODEL, &packs).await? else {
            if limit.is_some() {
                break;
            }
            tokio::select! {_=sleep(Duration::from_secs(2))=>{},_=shutdown.changed()=>break}
            continue;
        };
        stats.claims += 1;
        // Keep the request digest and costs local to this subject.
        let mut requests = Requests::default();
        // Leave thirty seconds for a fenced completion before lease expiry.
        let outcome = timeout(
            Duration::from_secs(150),
            classify(&sink, &client, &c, &mut requests),
        )
        .await
        .unwrap_or(Err(EnrichmentError::Timeout));
        stats.requests += u64::from(requests.count);
        stats.input += u64::from(requests.usage.input_tokens);
        stats.output += u64::from(requests.usage.output_tokens);
        // No stale claim publishes results or increments completion counters.
        let saved = match outcome {
            Ok(results) => {
                // Abstentions remain separate from negative evidence.
                let unknown = results
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, r)| r["value"] == "unknown")
                    .count();
                // Every response passed the exact version check.
                let saved = sink
                    .finish_enrichment(
                        &c,
                        EnrichmentResult {
                            input_sha256: requests.input_sha256(),
                            returned_model: MODEL.into(),
                            input_tokens: requests.usage.input_tokens,
                            output_tokens: requests.usage.output_tokens,
                            results,
                        },
                    )
                    .await?;
                if saved {
                    stats.complete += 1;
                    stats.abstentions += unknown as u64;
                }
                saved
            }
            Err(error @ EnrichmentError::Archive(_)) => return Err(error),
            Err(EnrichmentError::Skip(reason)) => {
                warn!(
                    product_id = c.product_id,
                    index = c.source_index,
                    profile = c.profile,
                    attempt = c.attempt,
                    reason,
                    "skipping unsupported subject; continue with next claim"
                );
                sink.fail_enrichment(&c, EnrichmentFailure::Skip(reason))
                    .await?
            }
            Err(error) => {
                // Global provider failures must not drain the archive queue.
                let (failure, stop) = disposition(&error, c.attempt);
                // Log only the safe reason and delay, never the provider body.
                let retry_secs = match failure {
                    EnrichmentFailure::Retry(_, delay) if !stop => {
                        stats.retries += 1;
                        Some(delay)
                    }
                    _ => {
                        stats.failures += 1;
                        None
                    }
                };
                warn!(product_id=c.product_id,index=c.source_index,profile=c.profile,attempt=c.attempt,%error,retry_secs,next=if stop{"stop and check configuration"}else if retry_secs.is_some(){"retry"}else{"mark failed"},"classification failed");
                // A failed write leaves ownership to expire naturally.
                let saved = sink.fail_enrichment(&c, failure).await?;
                if stop {
                    stats.report();
                    return Err(error);
                }
                saved
            }
        };
        if !saved {
            warn!(
                product_id = c.product_id,
                index = c.source_index,
                profile = c.profile,
                attempt = c.attempt,
                "claim expired or source changed; discarding result"
            );
        }
        if stats.claims.is_multiple_of(100) {
            stats.report();
        }
    }
    stats.report();
    Ok(())
}

#[cfg(test)]
mod tests;
