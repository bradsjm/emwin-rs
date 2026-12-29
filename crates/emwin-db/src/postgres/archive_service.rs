#![allow(missing_docs)]

use super::{PostgresMetadataSink, connection, query, write};
use crate::error::{PersistError, PersistResult};
use crate::sync::lock_unpoisoned;
use emwin_service::{
    ArchivedFeature, ArchivedIssue, ArchivedIssueListQuery, ArchivedPayload, ArchivedProductDetail,
    ArchivedProductSummary, CellAggregateQuery, CellAggregateResult, FacetAggregateQuery,
    FacetAggregateResult, FeatureListQuery, IncidentChange, IncidentChangeAction,
    IncidentChangeTrigger, IncidentCleanupResult, IncidentDetail, IncidentKey, IncidentListQuery,
    IncidentProductsQuery, IncidentSummary, PaginatedResponse, ProductListQuery,
    TimeseriesAggregateQuery, TimeseriesAggregateResult,
};
use sqlx::{Postgres, QueryBuilder, Row};
use std::sync::atomic::Ordering;
use tracing::info;

impl PostgresMetadataSink {
    /// Expires active incidents and records their cleanup events in the same transaction.
    pub async fn expire_active_incidents(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> PersistResult<IncidentCleanupResult> {
        let pool = self.ensure_pool().await?;
        // Publish only changes whose status and alert history both committed.
        let result: PersistResult<IncidentCleanupResult> = async {
            // Use the same publication order as product commits from other sink clones.
            let _publication = self.incident_publication.lock().await;
            // Roll back the projection if an event cannot be recorded.
            let mut tx = pool.begin().await?;
            // Use the returned rows without reloading the mutable projection.
            let changes = sqlx::query(
                "UPDATE incidents
                 SET current_status = 'expired',
                     last_updated_at = now()
                 WHERE current_status = 'active'
                   AND end_utc IS NOT NULL
                   AND end_utc < $1
                 RETURNING
                    office,
                    phenomena,
                    significance,
                    etn, event_year,
                    current_status,
                    latest_vtec_action,
                    issued_at,
                    start_utc,
                    end_utc,
                    last_updated_at,
                    first_product_id,
                    latest_product_id,
                    latest_product_timestamp_utc,NULL::boolean AS emergency, NULL::text AS damage_threat,
                    incident_cyclone(office,phenomena,significance,etn,event_year,$1) AS cyclone",
            )
            .bind(now)
            .map(|row| IncidentChange {
                change_facts_v1:Some(emwin_service::ChangeFacts{reasons:[emwin_service::ChangeReason::Terminal].into(),..Default::default()}),
                action: IncidentChangeAction::Updated,
                trigger: IncidentChangeTrigger::Cleanup,
                incident: query::incident_summary_from_row(&row),
            })
            .fetch_all(&mut *tx)
            .await?;
            write::insert_incident_source_events(&mut tx, &changes).await?;
            tx.commit().await.map_err(PersistError::from_commit)?;
            // Count changes before moving them into the broadcast channel.
            let expired_count = changes.len() as u64;
            self.publish_incident_changes(changes);
            Ok(IncidentCleanupResult { expired_count })
        }
        .await;
        if let Err(err) = &result {
            self.handle_runtime_error(err).await;
        }
        result
    }

    pub async fn list_incidents(
        &self,
        query: IncidentListQuery,
    ) -> PersistResult<PaginatedResponse<IncidentSummary>> {
        let pool = self.ensure_pool().await?;
        let result = query::list_incidents_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn get_incident(&self, key: &IncidentKey) -> PersistResult<Option<IncidentDetail>> {
        let pool = self.ensure_pool().await?;
        let mut builder = QueryBuilder::<Postgres>::new(query::incident_select_sql());
        builder
            .push(" WHERE office = ")
            .push_bind(&key.office)
            .push(" AND phenomena = ")
            .push_bind(&key.phenomena)
            .push(" AND significance = ")
            .push_bind(&key.significance)
            .push(" AND etn = ")
            .push_bind(key.etn)
            .push(" AND event_year = ")
            .push_bind(key.event_year);
        let result = builder
            .build()
            .fetch_optional(&pool)
            .await
            .map(|row| row.map(|row| query::incident_summary_from_row(&row)))
            .map_err(PersistError::from);

        match result {
            Ok(incident) => Ok(incident),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    /// Retrieve one cutoff-consistent history and motion suggestions.
    pub async fn get_incident_context(
        &self,
        key: &IncidentKey,
        at: chrono::DateTime<chrono::Utc>,
    ) -> PersistResult<Option<emwin_service::IncidentContext>> {
        let pool = self.ensure_pool().await?;
        let result = query::get_incident_context(&pool, key, at).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn list_incident_products(
        &self,
        key: &IncidentKey,
        query: IncidentProductsQuery,
    ) -> PersistResult<PaginatedResponse<ArchivedProductSummary>> {
        let pool = self.ensure_pool().await?;
        let result = query::list_incident_products_query(&pool, key, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn list_archived_products(
        &self,
        query: ProductListQuery,
    ) -> PersistResult<PaginatedResponse<ArchivedProductSummary>> {
        let pool = self.ensure_pool().await?;
        let result = query::list_archived_products_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn get_archived_product(
        &self,
        product_id: i64,
    ) -> PersistResult<Option<ArchivedProductDetail>> {
        let pool = self.ensure_pool().await?;
        let mut builder =
            QueryBuilder::<Postgres>::new(query::archived_product_detail_select_sql());
        builder.push(" WHERE id = ").push_bind(product_id);
        let result = builder
            .build()
            .fetch_optional(&pool)
            .await
            .map(|row| row.map(|row| query::archived_product_detail_from_row(&row)))
            .map_err(PersistError::from);

        match result {
            Ok(product) => Ok(product),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn list_archived_issues(
        &self,
        query: ArchivedIssueListQuery,
    ) -> PersistResult<PaginatedResponse<ArchivedIssue>> {
        let pool = self.ensure_pool().await?;
        let result = query::list_archived_issues_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn get_archived_issue(&self, issue_id: i64) -> PersistResult<Option<ArchivedIssue>> {
        let pool = self.ensure_pool().await?;
        let result = query::get_archived_issue_query(&pool, issue_id).await;
        match result {
            Ok(issue) => Ok(issue),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn read_archived_payload(
        &self,
        product_id: i64,
    ) -> PersistResult<Option<ArchivedPayload>> {
        let pool = self.ensure_pool().await?;
        let mut builder = QueryBuilder::<Postgres>::new(
            "SELECT filename, payload_location FROM products WHERE id = ",
        );
        builder.push_bind(product_id);
        let row = builder
            .build()
            .fetch_optional(&pool)
            .await
            .map_err(PersistError::from);

        let Some(row) = (match row {
            Ok(row) => row,
            Err(err) => {
                self.handle_runtime_error(&err).await;
                return Err(err);
            }
        }) else {
            return Ok(None);
        };

        let filename = row.get::<String, _>("filename");
        let payload_location = row.get::<String, _>("payload_location");
        let bytes = self.blob_reader.read(&payload_location).await?;
        Ok(Some(ArchivedPayload { filename, bytes }))
    }

    pub async fn list_archived_features(
        &self,
        query: FeatureListQuery,
    ) -> PersistResult<PaginatedResponse<ArchivedFeature>> {
        let pool = self.ensure_pool().await?;
        let result = query::list_archived_features_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn list_facet_aggregate(
        &self,
        query: FacetAggregateQuery,
    ) -> PersistResult<FacetAggregateResult> {
        let pool = self.ensure_pool().await?;
        let result = query::list_facet_aggregate_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub async fn list_timeseries_aggregate(
        &self,
        query: TimeseriesAggregateQuery,
    ) -> PersistResult<TimeseriesAggregateResult> {
        let pool = self.ensure_pool().await?;
        let result = query::list_timeseries_aggregate_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    /// Return the matching map features.
    pub async fn list_situation_layer(
        &self,
        query: emwin_service::SituationLayerQuery,
    ) -> PersistResult<Vec<emwin_service::SituationFeature>> {
        // Record connection failures through the shared archive health path.
        let pool = self.ensure_pool().await?;
        // Use one statement for a consistent response.
        let result = query::list_situation_layer(&pool, query).await;
        if let Err(err) = &result {
            self.handle_runtime_error(err).await;
        }
        result
    }

    /// Rank intersecting cells by operational activity.
    pub async fn list_situation_hotspots(
        &self,
        query: emwin_service::SituationHotspotsQuery,
    ) -> PersistResult<Vec<emwin_service::SituationHotspot>> {
        // Record connection failures through the shared archive health path.
        let pool = self.ensure_pool().await?;
        // Use one statement for a consistent response.
        let result = query::list_situation_hotspots(&pool, query).await;
        if let Err(err) = &result {
            self.handle_runtime_error(err).await;
        }
        result
    }

    /// Summarize current and recent activity.
    pub async fn get_situation_summary(
        &self,
        query: emwin_service::SituationSummaryQuery,
    ) -> PersistResult<emwin_service::SituationSummary> {
        // Record connection failures through the shared archive health path.
        let pool = self.ensure_pool().await?;
        // Use one statement for a consistent response.
        let result = query::get_situation_summary(&pool, query).await;
        if let Err(err) = &result {
            self.handle_runtime_error(err).await;
        }
        result
    }

    /// Compare two instants under the same archive snapshot.
    pub async fn get_point_context(
        &self,
        query: emwin_service::PointContextQuery,
    ) -> PersistResult<emwin_service::PointContext> {
        // Record connection failures through the shared archive health path.
        let pool = self.ensure_pool().await?;
        // Use one transaction for a consistent response.
        let result = query::get_point_context(&pool, query).await;
        if let Err(err) = &result {
            self.handle_runtime_error(err).await;
        }
        result
    }

    pub async fn list_cell_aggregate(
        &self,
        query: CellAggregateQuery,
    ) -> PersistResult<CellAggregateResult> {
        query.validate().map_err(query::map_service_error)?;
        let pool = self.ensure_pool().await?;
        let result = query::list_cell_aggregate_query(&pool, query).await;
        match result {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle_runtime_error(&err).await;
                Err(err)
            }
        }
    }

    pub(super) async fn handle_runtime_error(&self, err: &PersistError) {
        if err.should_reset_postgres_pool() {
            let connect_target = connection::connection_target(&self.config)
                .unwrap_or_else(|_| "postgres target unavailable".to_string());
            let mut guard = lock_unpoisoned(&self.pool);
            if guard.is_some() {
                info!(
                    target = %connect_target,
                    connect_timeout_secs = self.config.connect_timeout.as_secs_f64(),
                    error = %err,
                    "dropping cached postgres pool; next operation will reconnect"
                );
                *guard = None;
                self.reconnect_pending.store(true, Ordering::Release);
            }
        }
    }

    pub(super) fn publish_incident_changes(
        &self,
        changes: impl IntoIterator<Item = IncidentChange>,
    ) {
        for change in changes {
            let _ = self.incident_change_tx.send(change);
        }
    }
}
