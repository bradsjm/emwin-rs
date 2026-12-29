use super::models::{
    ArchivedFeature, ArchivedIssue, ArchivedPayload, ArchivedProductDetail, ArchivedProductSummary,
    CellAggregateResult, FacetAggregateResult, IncidentDetail, IncidentSummary, PaginatedResponse,
    TimeseriesAggregateResult,
};
use super::query::{
    ArchivedIssueListQuery, CellAggregateQuery, FacetAggregateQuery, FeatureListQuery, IncidentKey,
    IncidentListQuery, IncidentProductsQuery, ProductListQuery, TimeseriesAggregateQuery,
};
use crate::error::ServiceResult;
use std::future::Future;
use std::pin::Pin;

/// Boxed future type used by service traits to avoid forcing async-trait.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Stable archive query interface implemented by storage adapters.
pub trait ArchiveQueryService: Send + Sync {
    fn list_incidents(
        &self,
        query: IncidentListQuery,
    ) -> BoxFuture<'_, ServiceResult<PaginatedResponse<IncidentSummary>>>;
    /// Read official history and separate possible motion links at the cutoff.
    fn get_incident_context<'a>(
        &'a self,
        key: &'a IncidentKey,
        at: chrono::DateTime<chrono::Utc>,
    ) -> BoxFuture<'a, ServiceResult<Option<super::IncidentContext>>>;
    fn get_incident<'a>(
        &'a self,
        key: &'a IncidentKey,
    ) -> BoxFuture<'a, ServiceResult<Option<IncidentDetail>>>;
    fn list_incident_products<'a>(
        &'a self,
        key: &'a IncidentKey,
        query: IncidentProductsQuery,
    ) -> BoxFuture<'a, ServiceResult<PaginatedResponse<ArchivedProductSummary>>>;
    fn list_archived_products(
        &self,
        query: ProductListQuery,
    ) -> BoxFuture<'_, ServiceResult<PaginatedResponse<ArchivedProductSummary>>>;
    fn get_archived_product(
        &self,
        product_id: i64,
    ) -> BoxFuture<'_, ServiceResult<Option<ArchivedProductDetail>>>;
    fn list_archived_issues(
        &self,
        query: ArchivedIssueListQuery,
    ) -> BoxFuture<'_, ServiceResult<PaginatedResponse<ArchivedIssue>>>;
    fn get_archived_issue(
        &self,
        issue_id: i64,
    ) -> BoxFuture<'_, ServiceResult<Option<ArchivedIssue>>>;
    fn read_archived_payload(
        &self,
        product_id: i64,
    ) -> BoxFuture<'_, ServiceResult<Option<ArchivedPayload>>>;
    fn list_archived_features(
        &self,
        query: FeatureListQuery,
    ) -> BoxFuture<'_, ServiceResult<PaginatedResponse<ArchivedFeature>>>;
    fn list_facet_aggregate(
        &self,
        query: FacetAggregateQuery,
    ) -> BoxFuture<'_, ServiceResult<FacetAggregateResult>>;
    fn list_timeseries_aggregate(
        &self,
        query: TimeseriesAggregateQuery,
    ) -> BoxFuture<'_, ServiceResult<TimeseriesAggregateResult>>;
    /// Return the matching map features.
    fn list_situation_layer(
        &self,
        query: crate::SituationLayerQuery,
    ) -> BoxFuture<'_, ServiceResult<Vec<crate::SituationFeature>>>;

    /// Rank intersecting cells by operational activity.
    fn list_situation_hotspots(
        &self,
        query: crate::SituationHotspotsQuery,
    ) -> BoxFuture<'_, ServiceResult<Vec<crate::SituationHotspot>>>;

    /// Summarize current and recent activity.
    fn get_situation_summary(
        &self,
        query: crate::SituationSummaryQuery,
    ) -> BoxFuture<'_, ServiceResult<crate::SituationSummary>>;

    /// Compare two instants under the same archive snapshot.
    fn get_point_context(
        &self,
        query: crate::PointContextQuery,
    ) -> BoxFuture<'_, ServiceResult<crate::PointContext>>;

    fn list_cell_aggregate(
        &self,
        query: CellAggregateQuery,
    ) -> BoxFuture<'_, ServiceResult<CellAggregateResult>>;
}
