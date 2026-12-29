#![allow(missing_docs)]

use super::{PersistError, PersistResult, PostgresMetadataSink};
use emwin_service::{
    AlertContactPoint, AlertContactPointConfig, AlertContactPointInput, AlertDeliveryAttempt,
    AlertDeliveryStatus, AlertEvent, AlertMatchCriteria, AlertRule, AlertRuleInput,
    AlertRuleTarget, AlertSilence, AlertSilenceInput, AlertSimulationRequest,
    AlertSimulationResult, AlertSimulationSample, AlertSourceEvent, AlertSourceKind, FilterFactsV1,
    IncidentChange,
};
use sqlx::Row;

/// Outcome of a completed match, including suppression and delivery-key conflicts.
pub struct AlertRuleDecision {
    /// An event exists only for a new firing.
    pub event: Option<AlertEvent>,
    /// A cooldown suppression skips rendering entirely.
    pub cooldown_suppressed: bool,
}

/// Apply a result only while this worker owns the claim.
struct DeliveryAttemptUpdate<'a> {
    id: i64,
    claimed_at: chrono::DateTime<chrono::Utc>,
    attempt_no: i32,
    status: AlertDeliveryStatus,
    // Absolute deadline for callers that already have one.
    next_retry_at: Option<chrono::DateTime<chrono::Utc>>,
    // Delay from database finalization for worker retries.
    retry_after: Option<chrono::Duration>,
    response_code: Option<i32>,
    response_excerpt: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct AlertContactPointRecord {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub config: AlertContactPointConfig,
}

impl PostgresMetadataSink {
    /// Record a poll without allowing concurrent workers to move time backwards.
    pub async fn record_alert_poll(&self) -> PersistResult<()> {
        // A single row records activity for the entire queue.
        let pool = self.ensure_pool().await?;
        sqlx::query("INSERT INTO alerting.worker_status(singleton,last_poll_at) VALUES (TRUE,statement_timestamp())
            ON CONFLICT(singleton) DO UPDATE SET last_poll_at=GREATEST(worker_status.last_poll_at,EXCLUDED.last_poll_at)")
            .execute(&pool).await?;
        Ok(())
    }

    /// Read queue ages and terminal outcomes from one database snapshot.
    pub async fn alert_status(&self) -> PersistResult<emwin_service::AlertStatus> {
        // Keep this aggregate off the feed health path.
        let pool = self.ensure_pool().await?;
        // Aggregate each queue separately to avoid multiplying counts.
        let row=sqlx::query(
            "SELECT (SELECT last_poll_at FROM alerting.worker_status) AS last_poll_at, sources.*, deliveries.*
             FROM (SELECT count(*) AS pending_sources, min(created_at) AS oldest_pending_source_at
                   FROM alerting.source_events WHERE processed_at IS NULL) sources
             CROSS JOIN (
                SELECT count(*) FILTER (WHERE status='pending') AS pending,
                       count(*) FILTER (WHERE status='in_progress') AS in_progress,
                       count(*) FILTER (WHERE status='retry_pending') AS retry_pending,
                       min(created_at) FILTER (WHERE status IN ('pending','in_progress','retry_pending')) AS oldest_pending_delivery_at,
                       count(*) FILTER (WHERE status='delivered') AS delivered_24h,
                       count(*) FILTER (WHERE status='failed') AS failed_24h,
                       count(*) FILTER (WHERE status='suppressed') AS suppressed_24h
                FROM alerting.delivery_attempts
                WHERE status IN ('pending','in_progress','retry_pending') OR updated_at >= statement_timestamp()-interval '24 hours'
             ) deliveries"
        ).fetch_one(&pool).await?;
        Ok(emwin_service::AlertStatus {
            last_poll_at: row.get("last_poll_at"),
            pending_sources: row.get("pending_sources"),
            oldest_pending_source_at: row.get("oldest_pending_source_at"),
            pending: row.get("pending"),
            in_progress: row.get("in_progress"),
            retry_pending: row.get("retry_pending"),
            oldest_pending_delivery_at: row.get("oldest_pending_delivery_at"),
            delivered_24h: row.get("delivered_24h"),
            failed_24h: row.get("failed_24h"),
            suppressed_24h: row.get("suppressed_24h"),
        })
    }

    pub async fn list_alert_contact_points(&self) -> PersistResult<Vec<AlertContactPoint>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, name, enabled, kind, config_json, created_at, updated_at
             FROM alerting.contact_points
             ORDER BY id",
        )
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_contact_point).collect()
    }

    pub async fn get_alert_contact_point(
        &self,
        id: i64,
    ) -> PersistResult<Option<AlertContactPoint>> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "SELECT id, name, enabled, kind, config_json, created_at, updated_at
             FROM alerting.contact_points
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        row.map(map_alert_contact_point).transpose()
    }

    pub async fn get_alert_contact_point_record(
        &self,
        id: i64,
    ) -> PersistResult<Option<AlertContactPointRecord>> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "SELECT id, name, enabled, config_json
             FROM alerting.contact_points
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        row.map(|row| {
            Ok(AlertContactPointRecord {
                id: row.get("id"),
                name: row.get("name"),
                enabled: row.get("enabled"),
                config: decode_json(&row, "config_json")?,
            })
        })
        .transpose()
    }

    pub async fn create_alert_contact_point(
        &self,
        input: AlertContactPointInput,
    ) -> PersistResult<AlertContactPoint> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "INSERT INTO alerting.contact_points (name, kind, enabled, config_json)
             VALUES ($1, $2, $3, $4)
             RETURNING id, name, enabled, kind, config_json, created_at, updated_at",
        )
        .bind(&input.name)
        .bind(serde_label(input.config.kind())?)
        .bind(input.enabled)
        .bind(serde_json::to_value(&input.config).map_err(invalid_request)?)
        .fetch_one(&pool)
        .await?;
        map_alert_contact_point(row)
    }

    pub async fn update_alert_contact_point(
        &self,
        id: i64,
        input: AlertContactPointInput,
    ) -> PersistResult<Option<AlertContactPoint>> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "UPDATE alerting.contact_points
             SET name = $2,
                 kind = $3,
                 enabled = $4,
                 config_json = $5,
                 updated_at = now()
             WHERE id = $1
             RETURNING id, name, enabled, kind, config_json, created_at, updated_at",
        )
        .bind(id)
        .bind(&input.name)
        .bind(serde_label(input.config.kind())?)
        .bind(input.enabled)
        .bind(serde_json::to_value(&input.config).map_err(invalid_request)?)
        .fetch_optional(&pool)
        .await?;
        row.map(map_alert_contact_point).transpose()
    }

    pub async fn delete_alert_contact_point(&self, id: i64) -> PersistResult<bool> {
        let pool = self.ensure_pool().await?;
        let done = sqlx::query("DELETE FROM alerting.contact_points WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn list_alert_rules(&self) -> PersistResult<Vec<AlertRule>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, name, enabled, criteria_json, trigger_policy_json, template_json, activated_at, created_at, updated_at
             FROM alerting.rules
             ORDER BY id",
        )
        .fetch_all(&pool)
        .await?;
        let mut rules = Vec::with_capacity(rows.len());
        for row in rows {
            rules.push(self.map_alert_rule_row(row).await?);
        }
        Ok(rules)
    }

    pub async fn list_enabled_alert_rules(
        &self,
        source_kind: AlertSourceKind,
    ) -> PersistResult<Vec<AlertRule>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, name, enabled, criteria_json, trigger_policy_json, template_json, activated_at, created_at, updated_at
             FROM alerting.rules
             WHERE enabled = TRUE AND source_kind = $1
             ORDER BY id",
        )
        .bind(serde_label(source_kind)?)
        .fetch_all(&pool)
        .await?;
        let mut rules = Vec::with_capacity(rows.len());
        for row in rows {
            rules.push(self.map_alert_rule_row(row).await?);
        }
        Ok(rules)
    }

    pub async fn get_alert_rule(&self, id: i64) -> PersistResult<Option<AlertRule>> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "SELECT id, name, enabled, criteria_json, trigger_policy_json, template_json, activated_at, created_at, updated_at
             FROM alerting.rules
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        match row {
            Some(row) => Ok(Some(self.map_alert_rule_row(row).await?)),
            None => Ok(None),
        }
    }

    /// Validate the cooldown before storing the rule and its targets.
    pub async fn create_alert_rule(&self, input: AlertRuleInput) -> PersistResult<AlertRule> {
        validate_trigger(&input.trigger_policy)?;
        let pool = self.ensure_pool().await?;
        let source_kind = match &input.criteria {
            AlertMatchCriteria::ProductAvailable(_) => AlertSourceKind::ProductAvailable,
            AlertMatchCriteria::IncidentChange(_) => AlertSourceKind::IncidentChange,
        };
        let mut tx = pool.begin().await?;
        let row = sqlx::query(
            "INSERT INTO alerting.rules (
                name, source_kind, enabled, criteria_json, trigger_policy_json, template_json
             ) VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, name, enabled, criteria_json, trigger_policy_json, template_json, activated_at, created_at, updated_at",
        )
        .bind(&input.name)
        .bind(serde_label(source_kind)?)
        .bind(input.enabled)
        .bind(serde_json::to_value(&input.criteria).map_err(invalid_request)?)
        .bind(serde_json::to_value(&input.trigger_policy).map_err(invalid_request)?)
        .bind(serde_json::to_value(&input.template).map_err(invalid_request)?)
        .fetch_one(&mut *tx)
        .await?;
        let rule_id: i64 = row.get("id");
        replace_rule_targets(&mut tx, rule_id, &input.targets).await?;
        tx.commit().await?;
        self.get_alert_rule(rule_id).await?.ok_or_else(|| {
            PersistError::InvalidRequest("created alert rule could not be reloaded".into())
        })
    }

    /// Reject invalid cooldowns before changing any part of the saved rule.
    pub async fn update_alert_rule(
        &self,
        id: i64,
        input: AlertRuleInput,
    ) -> PersistResult<Option<AlertRule>> {
        validate_trigger(&input.trigger_policy)?;
        let pool = self.ensure_pool().await?;
        let source_kind = match &input.criteria {
            AlertMatchCriteria::ProductAvailable(_) => AlertSourceKind::ProductAvailable,
            AlertMatchCriteria::IncidentChange(_) => AlertSourceKind::IncidentChange,
        };
        let mut tx = pool.begin().await?;
        // Take the row lock before sampling activation time, even if an editor has to wait.
        sqlx::query("SELECT id FROM alerting.rules WHERE id = $1 FOR NO KEY UPDATE")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // Reset activation only when the locked row transitions to enabled.
        let row = sqlx::query(
            "UPDATE alerting.rules
             SET name = $2,
                 source_kind = $3,
                 enabled = $4,
                 criteria_json = $5,
                 trigger_policy_json = $6,
                 template_json = $7,
                 activated_at = CASE WHEN NOT enabled AND $4 THEN clock_timestamp() ELSE activated_at END,
                 updated_at = clock_timestamp()
             WHERE id = $1
             RETURNING id",
        )
        .bind(id)
        .bind(&input.name)
        .bind(serde_label(source_kind)?)
        .bind(input.enabled)
        .bind(serde_json::to_value(&input.criteria).map_err(invalid_request)?)
        .bind(serde_json::to_value(&input.trigger_policy).map_err(invalid_request)?)
        .bind(serde_json::to_value(&input.template).map_err(invalid_request)?)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(_) = row else {
            tx.rollback().await?;
            return Ok(None);
        };
        replace_rule_targets(&mut tx, id, &input.targets).await?;
        tx.commit().await?;
        self.get_alert_rule(id).await
    }

    pub async fn delete_alert_rule(&self, id: i64) -> PersistResult<bool> {
        let pool = self.ensure_pool().await?;
        let done = sqlx::query("DELETE FROM alerting.rules WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn list_alert_silences(&self) -> PersistResult<Vec<AlertSilence>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, criteria_json, starts_at, ends_at, reason, created_at
             FROM alerting.silences
             ORDER BY starts_at DESC, id DESC",
        )
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_silence).collect()
    }

    /// Evaluate silences at the caller's specified UTC timestamp.
    pub async fn list_active_alert_silences(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> PersistResult<Vec<AlertSilence>> {
        self.active_silences_at(Some(now)).await
    }

    /// Read silences active at evaluation time, independent of the worker's clock.
    pub async fn list_current_alert_silences(&self) -> PersistResult<Vec<AlertSilence>> {
        self.active_silences_at(None).await
    }

    /// Include both endpoints of the silence window.
    async fn active_silences_at(
        &self,
        at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> PersistResult<Vec<AlertSilence>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, criteria_json, starts_at, ends_at, reason, created_at
             FROM alerting.silences
             WHERE COALESCE($1::timestamptz, now()) BETWEEN starts_at AND ends_at
             ORDER BY id",
        )
        .bind(at)
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_silence).collect()
    }

    pub async fn create_alert_silence(
        &self,
        input: AlertSilenceInput,
    ) -> PersistResult<AlertSilence> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "INSERT INTO alerting.silences (criteria_json, starts_at, ends_at, reason)
             VALUES ($1, $2, $3, $4)
             RETURNING id, criteria_json, starts_at, ends_at, reason, created_at",
        )
        .bind(serde_json::to_value(&input.criteria).map_err(invalid_request)?)
        .bind(input.starts_at)
        .bind(input.ends_at)
        .bind(&input.reason)
        .fetch_one(&pool)
        .await?;
        map_alert_silence(row)
    }

    pub async fn delete_alert_silence(&self, id: i64) -> PersistResult<bool> {
        let pool = self.ensure_pool().await?;
        let done = sqlx::query("DELETE FROM alerting.silences WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await?;
        Ok(done.rows_affected() > 0)
    }

    pub async fn list_alert_rule_events(&self, rule_id: i64) -> PersistResult<Vec<AlertEvent>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, rule_id, source_event_id, delivery_key, severity, title, body, payload_json, created_at
             FROM alerting.events
             WHERE rule_id = $1
             ORDER BY id DESC",
        )
        .bind(rule_id)
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_event).collect()
    }

    pub async fn get_alert_event(&self, id: i64) -> PersistResult<Option<AlertEvent>> {
        let pool = self.ensure_pool().await?;
        let row = sqlx::query(
            "SELECT id, rule_id, source_event_id, delivery_key, severity, title, body, payload_json, created_at
             FROM alerting.events
             WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        row.map(map_alert_event).transpose()
    }

    pub async fn list_alert_deliveries(&self) -> PersistResult<Vec<AlertDeliveryAttempt>> {
        let pool = self.ensure_pool().await?;
        let rows = sqlx::query(
            "SELECT id, alert_event_id, contact_point_id, delivery_key, attempt_no, status, claimed_at, next_retry_at, response_code, response_excerpt, delivered_at, created_at, updated_at
             FROM alerting.delivery_attempts
             ORDER BY id DESC",
        )
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_delivery_attempt).collect()
    }

    /// Use PostgreSQL time for both claiming and expiring source leases.
    pub async fn claim_pending_alert_source_events(
        &self,
        limit: i64,
        claim_lease: chrono::Duration,
    ) -> PersistResult<Vec<AlertSourceEvent>> {
        Ok(self
            .claim_alert_sources_with_progress(limit, claim_lease)
            .await?
            .into_iter()
            .map(|(event, _)| event)
            .collect())
    }

    /// Rotate expired claims behind waiting sources and return their durable progress.
    pub async fn claim_alert_sources_with_progress(
        &self,
        limit: i64,
        claim_lease: chrono::Duration,
    ) -> PersistResult<Vec<(AlertSourceEvent, Vec<i64>)>> {
        // Read the progress and claim token in the same update.
        let pool = self.ensure_pool().await?;
        // Bind the interval instead of subtracting an unchecked duration on the worker.
        let rows = sqlx::query(
            "WITH claimed AS (
                SELECT id
                FROM alerting.source_events
                WHERE processed_at IS NULL
                  AND (claimed_at IS NULL OR claimed_at <= now() - $2::interval)
                ORDER BY COALESCE(claimed_at, created_at), id
                LIMIT $1
                FOR UPDATE SKIP LOCKED
             )
             UPDATE alerting.source_events source_events
             SET claimed_at = now()
             FROM claimed
             WHERE source_events.id = claimed.id
             RETURNING source_events.id, source_events.source_kind, source_events.source_id, source_events.payload_json, source_events.source_timestamp, source_events.created_at, source_events.claimed_at, source_events.processed_at, source_events.completed_rule_ids",
        )
        .bind(limit)
        .bind(claim_lease)
        .fetch_all(&pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                // Keep recovery state separate from the public event payload.
                let completed = row.try_get("completed_rule_ids")?;
                Ok((map_alert_source_event(row)?, completed))
            })
            .collect()
    }

    /// Commit expired decisions only while the cached timing policies still apply.
    pub async fn complete_expired_alert_rules(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        rules: &[&AlertRule],
    ) -> PersistResult<bool> {
        // Preserve the same source-before-rule lock order as firing.
        let mut tx = self.ensure_pool().await?.begin().await?;
        // Batch version checks so a backlog does not require one transaction per rule.
        let ids: Vec<_> = rules.iter().map(|rule| rule.id).collect();
        if !record_rule_progress(&mut tx, id, claimed_at, &ids).await? {
            tx.rollback().await?;
            return Ok(false);
        }
        // Hold matching rows through commit. An edit may have extended the age limit.
        let versions: Vec<_> = rules.iter().map(|rule| rule.updated_at).collect();
        // Only unchanged rows can justify the cached skip decision.
        let locked = sqlx::query(
            "SELECT r.id FROM alerting.rules r
             JOIN unnest($1::bigint[], $2::timestamptz[]) cached(id, updated_at)
               ON r.id = cached.id AND r.updated_at = cached.updated_at
             ORDER BY r.id FOR SHARE OF r",
        )
        .bind(&ids)
        .bind(&versions)
        .fetch_all(&mut *tx)
        .await?;
        if locked.len() != rules.len() {
            tx.rollback().await?;
            return Err(PersistError::InvalidRequest(
                "rule changed during evaluation".into(),
            ));
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Save nonmatches and silence suppressions together under the current claim.
    pub async fn complete_alert_rules(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        rule_ids: &[i64],
    ) -> PersistResult<bool> {
        // No firing or attempts need to share this statement.
        let mut connection = self.ensure_pool().await?.acquire().await?;
        record_rule_progress(&mut connection, id, claimed_at, rule_ids).await
    }

    /// Discard partial progress only when the current owner finishes the source.
    pub async fn mark_alert_source_event_processed(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
    ) -> PersistResult<bool> {
        let pool = self.ensure_pool().await?;
        // Keep finalization conditional even after the last rule commits.
        let done = sqlx::query(
            "UPDATE alerting.source_events
             SET processed_at = now(), completed_rule_ids = '{}'
             WHERE id = $1 AND claimed_at = $2 AND processed_at IS NULL",
        )
        .bind(id)
        .bind(claimed_at)
        .execute(&pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Serialize positive cooldowns and enqueue targets atomically with a new firing.
    pub async fn insert_alert_event_with_attempts(
        &self,
        rule: &AlertRule,
        source_event_id: i64,
        delivery_key: &str,
        title: &str,
        body: &str,
        payload: serde_json::Value,
    ) -> PersistResult<Option<AlertEvent>> {
        Ok(self
            .insert_alert_match(rule, source_event_id, None, delivery_key, &payload, || {
                Ok((title.to_owned(), body.to_owned()))
            })
            .await?
            .and_then(|decision| decision.event))
    }

    /// Commit a claimed decision and its delivery work together. None means the claim was lost.
    pub async fn fire_claimed_alert_rule(
        &self,
        rule: &AlertRule,
        source: &AlertSourceEvent,
        delivery_key: &str,
        render: impl FnOnce() -> PersistResult<(String, String)>,
    ) -> PersistResult<Option<AlertRuleDecision>> {
        if source.claimed_at.is_none() {
            return Ok(None);
        }
        self.insert_alert_match(
            rule,
            source.id,
            source.claimed_at,
            delivery_key,
            &source.payload,
            render,
        )
        .await
    }

    /// Serialize cooldown checks after recording progress but before rendering the template.
    async fn insert_alert_match(
        &self,
        rule: &AlertRule,
        source_event_id: i64,
        claimed_at: Option<chrono::DateTime<chrono::Utc>>,
        delivery_key: &str,
        payload: &serde_json::Value,
        render: impl FnOnce() -> PersistResult<(String, String)>,
    ) -> PersistResult<Option<AlertRuleDecision>> {
        // The lock and cooldown query must see successive committed snapshots.
        let pool = self.ensure_pool().await?;
        // Do not inherit a session default that freezes the first snapshot.
        let mut tx = pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await?;
        if let Some(token) = claimed_at
            && !record_rule_progress(&mut tx, source_event_id, token, &[rule.id]).await?
        {
            tx.rollback().await?;
            return Ok(None);
        }
        if claimed_at.is_some() || rule.trigger_policy.cooldown_secs > 0 {
            // Serialize decisions with edits and competing firings, even without cooldown.
            let current = sqlx::query(
                "SELECT enabled, activated_at, trigger_policy_json, updated_at
                 FROM alerting.rules WHERE id = $1 FOR NO KEY UPDATE",
            )
            .bind(rule.id)
            .fetch_one(&mut *tx)
            .await?;
            if claimed_at.is_some() {
                // Take the time after any lock wait, using the stored source.
                let (source, now) = sqlx::query_as(
                    "SELECT LEAST(source_timestamp, created_at), statement_timestamp()
                     FROM alerting.source_events WHERE id = $1",
                )
                .bind(source_event_id)
                .fetch_one(&mut *tx)
                .await?;
                // Evaluate against the locked rule before rendering a cached template.
                let policy: emwin_service::AlertTriggerPolicy =
                    decode_json(&current, "trigger_policy_json")?;
                if !current.get::<bool, _>("enabled")
                    || !policy.is_current(current.get("activated_at"), source, now)
                {
                    tx.commit().await?;
                    return Ok(Some(AlertRuleDecision {
                        event: None,
                        cooldown_suppressed: false,
                    }));
                }
                if current.get::<chrono::DateTime<chrono::Utc>, _>("updated_at") != rule.updated_at
                {
                    tx.rollback().await?;
                    return Err(PersistError::InvalidRequest(
                        "rule changed during evaluation".into(),
                    ));
                }
            }
        }
        if rule.trigger_policy.cooldown_secs > 0 {
            // Legacy rows may predate validation on rule writes.
            let cooldown = checked_cooldown(rule.trigger_policy.cooldown_secs)?;
            // Resolve the durable source identity, not the event-specific delivery key.
            let recent: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM alerting.events e
                    JOIN alerting.source_events prior ON prior.id = e.source_event_id
                    JOIN alerting.source_events candidate ON candidate.id = $2
                    WHERE e.rule_id = $1
                      AND prior.source_kind = candidate.source_kind
                      AND prior.source_id = candidate.source_id
                      AND e.created_at >= statement_timestamp() - $3::interval
                 )",
            )
            .bind(rule.id)
            .bind(source_event_id)
            .bind(cooldown)
            .fetch_one(&mut *tx)
            .await?;
            if recent {
                tx.commit().await?;
                return Ok(Some(AlertRuleDecision {
                    event: None,
                    cooldown_suppressed: true,
                }));
            }
        }
        // A render error rolls back the pending completion with this transaction.
        let (title, body) = render()?;
        // Date the firing after any lock wait, not at transaction start.
        let inserted = sqlx::query(
            "INSERT INTO alerting.events (
                rule_id, source_event_id, delivery_key, severity, title, body, payload_json, created_at
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, statement_timestamp())
             ON CONFLICT (delivery_key) DO NOTHING
             RETURNING id, rule_id, source_event_id, delivery_key, severity, title, body, payload_json, created_at",
        )
        .bind(rule.id)
        .bind(source_event_id)
        .bind(delivery_key)
        .bind(rule.trigger_policy.severity.as_deref())
        .bind(title)
        .bind(body)
        .bind(payload)
        .fetch_optional(&mut *tx)
        .await?;
        // An existing delivery key already represents a completed match.
        let event = inserted.map(map_alert_event).transpose()?;
        if let Some(event) = &event {
            for target in &rule.targets {
                sqlx::query(
                    "INSERT INTO alerting.delivery_attempts (
                    alert_event_id, contact_point_id, delivery_key, attempt_no, status
                 ) VALUES ($1, $2, $3, 0, 'pending')",
                )
                .bind(event.id)
                .bind(target.contact_point_id)
                .bind(format!("{delivery_key}:{}", target.contact_point_id))
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(Some(AlertRuleDecision {
            event,
            cooldown_suppressed: false,
        }))
    }

    pub async fn rule_has_recent_alert_event(
        &self,
        rule_id: i64,
        source_id: &str,
        since: chrono::DateTime<chrono::Utc>,
    ) -> PersistResult<bool> {
        let pool = self.ensure_pool().await?;
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1
                FROM alerting.events events
                JOIN alerting.source_events source_events
                  ON source_events.id = events.source_event_id
                WHERE events.rule_id = $1
                  AND source_events.source_id = $2
                  AND events.created_at >= $3
            )",
        )
        .bind(rule_id)
        .bind(source_id)
        .bind(since)
        .fetch_one(&pool)
        .await?;
        Ok(exists)
    }

    pub async fn first_alert_source_event_timestamp(
        &self,
        source_kind: AlertSourceKind,
    ) -> PersistResult<Option<chrono::DateTime<chrono::Utc>>> {
        let pool = self.ensure_pool().await?;
        sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "SELECT source_timestamp
             FROM alerting.source_events
             WHERE source_kind = $1
             ORDER BY source_timestamp ASC, id ASC
             LIMIT 1",
        )
        .bind(serde_label(source_kind)?)
        .fetch_optional(&pool)
        .await
        .map_err(Into::into)
    }

    /// Use the database clock for both lease acquisition and reclamation.
    pub async fn claim_due_delivery_attempts(
        &self,
        limit: i64,
        claim_lease: chrono::Duration,
    ) -> PersistResult<Vec<AlertDeliveryAttempt>> {
        let pool = self.ensure_pool().await?;
        // Skip rows that are still being claimed by another worker.
        let rows = sqlx::query(
            "WITH claimed AS (
                SELECT id
                FROM alerting.delivery_attempts
                WHERE (
                    status IN ('pending', 'retry_pending')
                    AND (next_retry_at IS NULL OR next_retry_at <= now())
                  )
                  OR (
                    status = 'in_progress'
                    AND claimed_at <= now() - $2::interval
                  )
                ORDER BY COALESCE(claimed_at, next_retry_at, created_at), id
                LIMIT $1
                FOR UPDATE SKIP LOCKED
             )
             UPDATE alerting.delivery_attempts delivery_attempts
             SET status = 'in_progress',
                 claimed_at = now(),
                 updated_at = now()
             FROM claimed
             WHERE delivery_attempts.id = claimed.id
             RETURNING delivery_attempts.id, delivery_attempts.alert_event_id, delivery_attempts.contact_point_id, delivery_attempts.delivery_key, delivery_attempts.attempt_no, delivery_attempts.status, delivery_attempts.claimed_at, delivery_attempts.next_retry_at, delivery_attempts.response_code, delivery_attempts.response_excerpt, delivery_attempts.delivered_at, delivery_attempts.created_at, delivery_attempts.updated_at",
        )
        .bind(limit)
        .bind(claim_lease)
        .fetch_all(&pool)
        .await?;
        rows.into_iter().map(map_alert_delivery_attempt).collect()
    }

    /// Check ownership and timing before dispatch, suppressing obsolete work.
    pub async fn prepare_alert_delivery(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        claim_lease: chrono::Duration,
    ) -> PersistResult<bool> {
        // Serialize the decision with claim changes before sampling the rule and database clock.
        let pool = self.ensure_pool().await?;
        // A separate read-committed statement sees edits committed during the lock wait.
        let mut tx = pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await?;
        sqlx::query(
            "SELECT id FROM alerting.delivery_attempts
             WHERE id = $1 AND status = 'in_progress' AND claimed_at = $2 FOR UPDATE",
        )
        .bind(id)
        .bind(claimed_at)
        .execute(&mut *tx)
        .await?;
        // Take one consistent snapshot of eligibility while holding the attempt lock.
        let row = sqlx::query(
            "SELECT r.enabled, r.activated_at, r.trigger_policy_json,
                    LEAST(s.source_timestamp, s.created_at) AS source_time,
                    statement_timestamp() AS checked_at
             FROM alerting.delivery_attempts d
             JOIN alerting.events e ON e.id = d.alert_event_id
             JOIN alerting.rules r ON r.id = e.rule_id
             JOIN alerting.source_events s ON s.id = e.source_event_id
             WHERE d.id = $1 AND d.status = 'in_progress' AND d.claimed_at = $2
               AND d.claimed_at > statement_timestamp() - $3::interval",
        )
        .bind(id)
        .bind(claimed_at)
        .bind(claim_lease)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = row {
            // Classify suppressions without exposing the notification or destination.
            let policy: emwin_service::AlertTriggerPolicy =
                decode_json(&row, "trigger_policy_json")?;
            // A future-dated bulletin cannot bypass activation.
            let source = row.get("source_time");
            // A re-enabled rule starts a new activation window.
            let activation = row.get("activated_at");
            // Preserve the reason without counting a request that was never sent.
            let reason = if !row.get::<bool, _>("enabled") {
                "rule_disabled"
            } else if policy.is_current(activation, source, row.get("checked_at")) {
                tx.commit().await?;
                return Ok(true);
            } else if source < activation {
                "before_activation"
            } else {
                "expired"
            };
            // Do not finalize a suppression if the lease has since expired.
            let done = sqlx::query(
                "UPDATE alerting.delivery_attempts
                 SET status = 'suppressed', claimed_at = NULL, next_retry_at = NULL,
                     response_excerpt = $4, updated_at = clock_timestamp()
                 WHERE id = $1 AND status = 'in_progress' AND claimed_at = $2
                   AND claimed_at > clock_timestamp() - $3::interval",
            )
            .bind(id)
            .bind(claimed_at)
            .bind(claim_lease)
            .bind(reason)
            .execute(&mut *tx)
            .await?;
            if done.rows_affected() == 1 {
                tx.commit().await?;
                tracing::info!(
                    delivery_attempt_id = id,
                    reason,
                    "suppressed alert delivery"
                );
                return Ok(false);
            }
        }
        tx.rollback().await?;
        tracing::warn!(
            delivery_attempt_id = id,
            "delivery claim expired or changed; skipping dispatch for lease recovery"
        );
        Ok(false)
    }

    /// Record a successful delivery while the claim is current.
    pub async fn mark_delivery_attempt_delivered(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        attempt_no: i32,
        response_code: Option<i32>,
        response_excerpt: Option<&str>,
    ) -> PersistResult<bool> {
        self.update_delivery_attempt(DeliveryAttemptUpdate {
            id,
            claimed_at,
            attempt_no,
            status: AlertDeliveryStatus::Delivered,
            next_retry_at: None,
            retry_after: None,
            response_code,
            response_excerpt,
        })
        .await
        .map(|time| time.is_some())
    }

    /// Record a retry at an explicit UTC deadline.
    pub async fn mark_delivery_attempt_retry(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        attempt_no: i32,
        next_retry_at: chrono::DateTime<chrono::Utc>,
        response_code: Option<i32>,
        response_excerpt: Option<&str>,
    ) -> PersistResult<bool> {
        self.update_delivery_attempt(DeliveryAttemptUpdate {
            id,
            claimed_at,
            attempt_no,
            status: AlertDeliveryStatus::RetryPending,
            next_retry_at: Some(next_retry_at),
            retry_after: None,
            response_code,
            response_excerpt,
        })
        .await
        .map(|time| time.is_some())
    }

    /// Schedule a retry on the database clock and return its deadline, or None for a lost claim.
    pub async fn schedule_delivery_retry(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        attempt_no: i32,
        delay: chrono::Duration,
        response_code: Option<i32>,
        response_excerpt: Option<&str>,
    ) -> PersistResult<Option<chrono::DateTime<chrono::Utc>>> {
        self.update_delivery_attempt(DeliveryAttemptUpdate {
            id,
            claimed_at,
            attempt_no,
            status: AlertDeliveryStatus::RetryPending,
            next_retry_at: None,
            retry_after: Some(delay),
            response_code,
            response_excerpt,
        })
        .await
    }

    /// Record a terminal failure while the claim is current.
    pub async fn mark_delivery_attempt_failed(
        &self,
        id: i64,
        claimed_at: chrono::DateTime<chrono::Utc>,
        attempt_no: i32,
        response_code: Option<i32>,
        response_excerpt: Option<&str>,
    ) -> PersistResult<bool> {
        self.update_delivery_attempt(DeliveryAttemptUpdate {
            id,
            claimed_at,
            attempt_no,
            status: AlertDeliveryStatus::Failed,
            next_retry_at: None,
            retry_after: None,
            response_code,
            response_excerpt,
        })
        .await
        .map(|time| time.is_some())
    }

    pub async fn simulate_alerts(
        &self,
        request: &AlertSimulationRequest,
    ) -> PersistResult<AlertSimulationResult> {
        let pool = self.ensure_pool().await?;
        if request.start > request.end {
            return Err(PersistError::InvalidRequest(
                "simulation start must be on or before end".into(),
            ));
        }
        if request.sample_limit > 100 {
            return Err(PersistError::InvalidRequest(
                "sample_limit must be 100 or less".into(),
            ));
        }
        // Scan only sources that can match this rule.
        let kind = serde_label(match &request.criteria {
            AlertMatchCriteria::ProductAvailable(_) => AlertSourceKind::ProductAvailable,
            AlertMatchCriteria::IncidentChange(_) => AlertSourceKind::IncidentChange,
        })?;
        // Use a stable snapshot across pages without retaining the entire window.
        let mut tx = pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        // Include all IDs at the upper boundary on the first page.
        let mut cursor = (request.end, i64::MAX);
        // Count every match, but retain only the requested sample.
        let mut total_matches = 0usize;
        // Samples follow descending source and ID order.
        let mut samples = Vec::new();
        loop {
            // Limit decoded payloads to one page.
            let rows=sqlx::query("SELECT id,source_kind,source_id,payload_json,source_timestamp,created_at,claimed_at,processed_at
          FROM alerting.source_events WHERE source_kind=$1 AND source_timestamp >= $2
          AND (source_timestamp,id)<($3,$4) ORDER BY source_timestamp DESC,id DESC LIMIT 128")
          .bind(&kind).bind(request.start).bind(cursor.0).bind(cursor.1).fetch_all(&mut *tx).await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                cursor = (row.get("source_timestamp"), row.get("id"));
                let event = map_alert_source_event(row)?;
                if !self
                    .event_matches_criteria(&request.criteria, &event)
                    .await?
                {
                    continue;
                }
                total_matches += 1;
                if samples.len() < request.sample_limit {
                    samples.push(AlertSimulationSample {
                        source_event_id: event.id,
                        source_kind: event.source_kind,
                        source_id: event.source_id,
                        source_timestamp: event.source_timestamp,
                        payload: event.payload,
                    });
                }
            }
        }
        tx.commit().await?;
        Ok(AlertSimulationResult {
            total_matches,
            samples,
        })
    }

    pub async fn event_matches_criteria(
        &self,
        criteria: &AlertMatchCriteria,
        event: &AlertSourceEvent,
    ) -> PersistResult<bool> {
        match criteria {
            AlertMatchCriteria::ProductAvailable(input) => {
                if event.source_kind != AlertSourceKind::ProductAvailable {
                    return Ok(false);
                }
                // Match the immutable event snapshot, never the mutable archive projection.
                let facts = self.product_filter_facts(event)?;
                let filter = emwin_service::FileEventFilter::try_from_input(input.as_ref())
                    .map_err(|err| PersistError::InvalidRequest(err.message))?;
                Ok(filter.matches_facts(&facts))
            }
            AlertMatchCriteria::IncidentChange(input) => {
                if event.source_kind != AlertSourceKind::IncidentChange {
                    return Ok(false);
                }
                let change: IncidentChange =
                    serde_json::from_value(event.payload.clone()).map_err(invalid_request)?;
                Ok(incident_filter_matches(input.as_ref(), &change))
            }
        }
    }

    /// Decode the immutable product filter facts stored on a source event.
    pub fn product_filter_facts(&self, event: &AlertSourceEvent) -> PersistResult<FilterFactsV1> {
        // Read only the versioned facts member frozen with the event.
        let raw = event.payload.get("filter_facts_v1").ok_or_else(|| {
            PersistError::InvalidRequest(format!(
                "product source event {} is missing filter_facts_v1; a fresh archive is required",
                event.id
            ))
        })?;
        serde_json::from_value(raw.clone()).map_err(|err| {
            PersistError::InvalidRequest(format!(
                "product source event {} has malformed filter_facts_v1 ({err}); a fresh archive is required",
                event.id
            ))
        })
    }

    async fn map_alert_rule_row(&self, row: sqlx::postgres::PgRow) -> PersistResult<AlertRule> {
        let id: i64 = row.get("id");
        let pool = self.ensure_pool().await?;
        let target_rows = sqlx::query(
            "SELECT contact_point_id, position
             FROM alerting.rule_targets
             WHERE rule_id = $1
             ORDER BY position, contact_point_id",
        )
        .bind(id)
        .fetch_all(&pool)
        .await?;
        Ok(AlertRule {
            activated_at: row.get("activated_at"),
            id,
            name: row.get("name"),
            enabled: row.get("enabled"),
            criteria: decode_json(&row, "criteria_json")?,
            trigger_policy: decode_json(&row, "trigger_policy_json")?,
            template: decode_json(&row, "template_json")?,
            targets: target_rows
                .into_iter()
                .map(|target| AlertRuleTarget {
                    contact_point_id: target.get("contact_point_id"),
                    position: target.get("position"),
                })
                .collect(),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    /// Return the retry deadline or terminal update time, and no row for a stale claim.
    async fn update_delivery_attempt(
        &self,
        update: DeliveryAttemptUpdate<'_>,
    ) -> PersistResult<Option<chrono::DateTime<chrono::Utc>>> {
        let pool = self.ensure_pool().await?;
        Ok(sqlx::query_scalar(
            "UPDATE alerting.delivery_attempts
             SET attempt_no = $2,
                 status = $3,
                 next_retry_at = COALESCE($4::timestamptz, now() + $8::interval),
                 response_code = $5,
                 response_excerpt = $6,
                 claimed_at = CASE WHEN $3 = 'delivered' THEN claimed_at ELSE NULL END,
                 delivered_at = CASE WHEN $3 = 'delivered' THEN now() ELSE delivered_at END,
                 updated_at = now()
             WHERE id = $1 AND claimed_at = $7 AND status = 'in_progress'
             RETURNING COALESCE(next_retry_at, updated_at)",
        )
        .bind(update.id)
        .bind(update.attempt_no)
        .bind(serde_label(update.status)?)
        .bind(update.next_retry_at)
        .bind(update.response_code)
        .bind(update.response_excerpt)
        .bind(update.claimed_at)
        .bind(update.retry_after)
        .fetch_optional(&pool)
        .await?)
    }
}

/// Append only unfinished decisions while holding the original source claim.
async fn record_rule_progress(
    connection: &mut sqlx::PgConnection,
    id: i64,
    claimed_at: chrono::DateTime<chrono::Utc>,
    rule_ids: &[i64],
) -> PersistResult<bool> {
    // The update locks the source until the accompanying firing commits or rolls back.
    let done = sqlx::query(
        "UPDATE alerting.source_events
         SET completed_rule_ids = completed_rule_ids || $3::bigint[]
         WHERE id = $1 AND claimed_at = $2 AND processed_at IS NULL
           AND NOT (completed_rule_ids && $3::bigint[])",
    )
    .bind(id)
    .bind(claimed_at)
    .bind(rule_ids)
    .execute(connection)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Check the timing policy before storing a rule.
fn validate_trigger(policy: &emwin_service::AlertTriggerPolicy) -> PersistResult<()> {
    if policy.max_age_secs == 0 {
        return Err(PersistError::InvalidRequest(
            "max_age_secs must be greater than 0".into(),
        ));
    }
    checked_cooldown(policy.cooldown_secs)?;
    Ok(())
}

/// Validate the database interval range.
fn checked_cooldown(seconds: u64) -> PersistResult<chrono::Duration> {
    // PostgreSQL timestamps start at Julian day zero, 2,440,588 days before Unix time.
    const POSTGRES_MIN_SECONDS: i64 = -2_440_588 * 86_400;
    i64::try_from(seconds)
        .ok()
        .and_then(chrono::Duration::try_seconds)
        .filter(|duration| {
            chrono::Utc::now()
                .checked_sub_signed(*duration)
                .is_some_and(|date| date.timestamp() >= POSTGRES_MIN_SECONDS)
        })
        .ok_or_else(|| {
            PersistError::InvalidRequest("cooldown_secs exceeds the supported date range".into())
        })
}

async fn replace_rule_targets(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    rule_id: i64,
    targets: &[AlertRuleTarget],
) -> PersistResult<()> {
    sqlx::query("DELETE FROM alerting.rule_targets WHERE rule_id = $1")
        .bind(rule_id)
        .execute(&mut **tx)
        .await?;
    for target in targets {
        sqlx::query(
            "INSERT INTO alerting.rule_targets (rule_id, contact_point_id, position)
             VALUES ($1, $2, $3)",
        )
        .bind(rule_id)
        .bind(target.contact_point_id)
        .bind(target.position)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn map_alert_contact_point(row: sqlx::postgres::PgRow) -> PersistResult<AlertContactPoint> {
    let config: AlertContactPointConfig = decode_json(&row, "config_json")?;
    Ok(AlertContactPoint {
        id: row.get("id"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        kind: config.kind(),
        config: config.redact(),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

fn map_alert_silence(row: sqlx::postgres::PgRow) -> PersistResult<AlertSilence> {
    Ok(AlertSilence {
        id: row.get("id"),
        criteria: decode_json(&row, "criteria_json")?,
        starts_at: row.get("starts_at"),
        ends_at: row.get("ends_at"),
        reason: row.get("reason"),
        created_at: row.get("created_at"),
    })
}

fn map_alert_event(row: sqlx::postgres::PgRow) -> PersistResult<AlertEvent> {
    Ok(AlertEvent {
        id: row.get("id"),
        rule_id: row.get("rule_id"),
        source_event_id: row.get("source_event_id"),
        delivery_key: row.get("delivery_key"),
        severity: row.get("severity"),
        title: row.get("title"),
        body: row.get("body"),
        payload: row.get("payload_json"),
        created_at: row.get("created_at"),
    })
}

fn map_alert_delivery_attempt(row: sqlx::postgres::PgRow) -> PersistResult<AlertDeliveryAttempt> {
    let status_str: String = row.get("status");
    Ok(AlertDeliveryAttempt {
        id: row.get("id"),
        alert_event_id: row.get("alert_event_id"),
        contact_point_id: row.get("contact_point_id"),
        delivery_key: row.get("delivery_key"),
        attempt_no: row.get("attempt_no"),
        status: serde_json::from_value(serde_json::Value::String(status_str))
            .map_err(invalid_request)?,
        claimed_at: row.get("claimed_at"),
        next_retry_at: row.get("next_retry_at"),
        response_code: row.get("response_code"),
        response_excerpt: row.get("response_excerpt"),
        delivered_at: row.get("delivered_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

fn map_alert_source_event(row: sqlx::postgres::PgRow) -> PersistResult<AlertSourceEvent> {
    let source_kind: String = row.get("source_kind");
    Ok(AlertSourceEvent {
        id: row.get("id"),
        source_kind: serde_json::from_value(serde_json::Value::String(source_kind))
            .map_err(invalid_request)?,
        source_id: row.get("source_id"),
        payload: row.get("payload_json"),
        source_timestamp: row.get("source_timestamp"),
        created_at: row.get("created_at"),
        claimed_at: row.get("claimed_at"),
        processed_at: row.get("processed_at"),
    })
}

fn decode_json<T>(row: &sqlx::postgres::PgRow, field: &str) -> PersistResult<T>
where
    T: for<'de> serde::Deserialize<'de>,
{
    serde_json::from_value(row.get(field)).map_err(invalid_request)
}

fn invalid_request(err: impl std::fmt::Display) -> PersistError {
    PersistError::InvalidRequest(err.to_string())
}

fn serde_label<T: serde::Serialize>(value: T) -> PersistResult<String> {
    serde_json::to_value(value)
        .map_err(invalid_request)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| {
            PersistError::InvalidRequest("serde value did not serialize to string".into())
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postgres::PostgresConfig;
    use chrono::Utc;

    fn source_event(payload: serde_json::Value) -> AlertSourceEvent {
        AlertSourceEvent {
            id: 7,
            source_kind: AlertSourceKind::ProductAvailable,
            source_id: "42".into(),
            payload,
            source_timestamp: Utc::now(),
            created_at: Utc::now(),
            claimed_at: None,
            processed_at: None,
        }
    }

    #[test]
    fn product_filter_facts_fail_closed_on_missing_or_malformed_snapshot() {
        let sink = PostgresMetadataSink::new(PostgresConfig::new("postgres://localhost/unused"));
        let missing = source_event(serde_json::json!({"product": {}}));
        let error = sink
            .product_filter_facts(&missing)
            .expect_err("missing facts");
        assert!(error.to_string().contains("filter_facts_v1"));
        assert!(error.to_string().contains("fresh archive"));
        let malformed = source_event(serde_json::json!({
            "filter_facts_v1": {"filename": 7}
        }));
        let error = sink
            .product_filter_facts(&malformed)
            .expect_err("malformed facts");
        assert!(error.to_string().contains("filter_facts_v1"));
        assert!(error.to_string().contains("fresh archive"));
    }
}
