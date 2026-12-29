//! Short database operations around long-running external classifications.

use super::{PersistResult, PostgresMetadataSink};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Row;
use std::collections::BTreeMap;

/// Snapshot of one committed source unit and its claim identity.
#[derive(Debug)]
pub struct EnrichmentClaim {
    /// Stable archive product ID.
    pub product_id: i64,
    /// Replacement counter for corrections with the same archive ID.
    generation: i64,
    /// Source unit and question family.
    pub profile: String,
    /// Accepted segment or report position.
    pub source_index: i32,
    /// Exact requested version.
    model: String,
    /// Immutable revision for this attempt.
    pack: String,
    /// Digest of the retained payload.
    pub content_sha256: String,
    /// Monotonic fencing token for concurrent and restarted workers.
    pub attempt: i32,
    /// Original parsing reference in Unix seconds.
    pub source_timestamp_utc: i64,
    /// One report or all archived identity tuples for this segment.
    pub subject: Value,
}

/// Complete validated decisions, including all provider passes.
pub struct EnrichmentResult {
    /// Exact outbound digest.
    pub input_sha256: String,
    /// Model verified on every response.
    pub returned_model: String,
    /// Total billed tokens.
    pub input_tokens: u32,
    /// Total answer tokens.
    pub output_tokens: u32,
    /// Normalized question map with supporting evidence.
    pub results: Value,
}

/// The worker owns retry policy, not the persistence layer.
pub enum EnrichmentFailure {
    /// Ineligible source text.
    Skip(&'static str),
    /// Terminal failure for this generation and pack.
    Failed(&'static str),
    /// Retry after the given number of seconds.
    Retry(&'static str, u32),
}

impl PostgresMetadataSink {
    /// Reserve one due subject and commit before any external I/O.
    pub async fn claim_enrichment(
        &self,
        since: DateTime<Utc>,
        model: &str,
        packs: &BTreeMap<String, String>,
    ) -> PersistResult<Option<EnrichmentClaim>> {
        // Final-attempt crashes leave no worker to mark the row failed.
        let pool = self.ensure_pool().await?;
        sqlx::query("UPDATE enrichment_results SET state='failed', failure_code='lease_expired', lease_until=NULL WHERE state='running' AND attempts>=4 AND lease_until<=now()")
            .execute(&pool).await?;
        // A new statement sees the winner's lease and advances to the next due subject.
        loop {
            // No candidate means idle; a candidate without ownership means contention.
            let Some(r) = sqlx::query(include_str!("claim_enrichment.sql"))
                .bind(since)
                .bind(model)
                .bind(sqlx::types::Json(packs))
                .fetch_optional(&pool)
                .await?
            else {
                return Ok(None);
            };
            // Only the successful RETURNING row contains an issued claim.
            let Some(product_id) = r.get::<Option<i64>, _>("product_id") else {
                continue;
            };
            return Ok(Some(EnrichmentClaim {
                product_id,
                generation: r.get("enrichment_generation"),
                profile: r.get("profile"),
                source_index: r.get("source_index"),
                model: r.get("model"),
                pack: r.get("pack_sha256"),
                content_sha256: r.get("content_sha256"),
                attempt: r.get("attempts"),
                source_timestamp_utc: r.get("source_timestamp_utc"),
                subject: r.get::<Option<Value>, _>("subject").unwrap_or_default(),
            }));
        }
    }

    /// Commit a complete response only if the claim still owns this source.
    pub async fn finish_enrichment(
        &self,
        claim: &EnrichmentClaim,
        result: EnrichmentResult,
    ) -> PersistResult<bool> {
        self.resolve_enrichment(claim, Ok(result)).await
    }

    /// Release the claim without publishing any partial answers.
    pub async fn fail_enrichment(
        &self,
        claim: &EnrichmentClaim,
        failure: EnrichmentFailure,
    ) -> PersistResult<bool> {
        self.resolve_enrichment(claim, Err(failure)).await
    }

    /// Apply the same product and lease fences to every transition.
    async fn resolve_enrichment(
        &self,
        c: &EnrichmentClaim,
        outcome: Result<EnrichmentResult, EnrichmentFailure>,
    ) -> PersistResult<bool> {
        // Only retries acquire a new due time.
        let (state, code, delay) = match &outcome {
            Ok(_) => ("complete", None, None),
            Err(EnrichmentFailure::Skip(code)) => ("skipped", Some(code), None),
            Err(EnrichmentFailure::Failed(code)) => ("failed", Some(code), None),
            Err(EnrichmentFailure::Retry(code, delay)) => {
                ("retry", Some(code), Some(i64::from(*delay)))
            }
        };
        // Missing metadata remains null on every unsuccessful outcome.
        let result = outcome.as_ref().ok();
        // A zero row count signals replacement or loss of ownership.
        let update = sqlx::query(
            "UPDATE enrichment_results r SET state=$9, failure_code=$10, lease_until=NULL,
          next_attempt_at=now()+$11::bigint*interval '1 second',
          completed_at=CASE WHEN $9='complete' THEN now() END,input_sha256=$12,returned_model=$13,
          input_tokens=$14,output_tokens=$15,result_json=$16
          FROM products p WHERE p.id=r.product_id AND r.product_id=$1
          AND r.enrichment_generation=$2 AND p.enrichment_generation=r.enrichment_generation
          AND r.profile=$3 AND r.source_index=$4 AND r.model=$5 AND r.pack_sha256=$6
          AND r.content_sha256=$7 AND p.content_sha256=r.content_sha256 AND r.attempts=$8
          AND r.state='running' AND r.lease_until>clock_timestamp()",
        )
        .bind(c.product_id)
        .bind(c.generation)
        .bind(&c.profile)
        .bind(c.source_index)
        .bind(&c.model)
        .bind(&c.pack)
        .bind(&c.content_sha256)
        .bind(c.attempt)
        .bind(state)
        .bind(code)
        .bind(delay)
        .bind(result.as_ref().map(|r| &r.input_sha256))
        .bind(result.as_ref().map(|r| &r.returned_model))
        .bind(result.as_ref().map(|r| i64::from(r.input_tokens)))
        .bind(result.as_ref().map(|r| i64::from(r.output_tokens)))
        .bind(result.map(|r| &r.results))
        .execute(&self.ensure_pool().await?)
        .await?;
        Ok(update.rows_affected() == 1)
    }
}
