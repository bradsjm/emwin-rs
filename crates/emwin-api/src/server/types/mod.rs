//! Shared state and response payloads for live server mode.
//!
//! Keeping these types in one place helps the HTTP layer, ingest loop, and retention code agree
//! on stable payload shapes without circular dependencies.

#![allow(missing_docs)]

mod alerting;
mod filters;
mod payloads;
mod query;
mod state;
mod urls;

pub(crate) use alerting::{
    AlertContactPointInputPayload, AlertContactPointPayload, AlertContactPointsResponse,
    AlertDeliveriesResponse, AlertDeliveryAttemptPayload, AlertEventPayload,
    AlertRuleEventsResponse, AlertRuleInputPayload, AlertRulePayload,
    AlertRuleSimulationRequestPayload, AlertRuleSimulationWindowPayload, AlertRuleTargetPayload,
    AlertRulesResponse, AlertSilenceInputPayload, AlertSilencePayload, AlertSilencesResponse,
    AlertSimulationResultPayload, AlertSimulationSamplePayload, AlertTestResponse,
};
pub(crate) use filters::{EventFilter, IncidentEventFilter};
pub(crate) use payloads::{
    ArchiveIssuePayload, ArchiveIssueResponse, ArchiveIssuesResponse, ArchiveProductDetailPayload,
    ArchiveProductResponse, ArchiveProductSummaryPayload, ArchiveStatus, ArchivedFeaturePayload,
    CellAggregateResponse, CompletedFileEventPayload, CompletedFilePayload, FacetAggregateResponse,
    FeatureCollectionResponse, FeaturesResponse, FilesResponse, GeoJsonFeature, HealthResponse,
    IncidentDetailPayload, IncidentEventPayload, IncidentProductsResponse, IncidentResponse,
    IncidentSummaryPayload, IncidentsResponse, MetricsPayload, ProductsResponse,
    TimeseriesAggregateResponse,
};
pub(crate) use query::{
    ArchiveFilterParams, ArchiveIssuesQuery, CellAggregateHttpQuery, EventsQuery,
    FacetAggregateHttpQuery, FeaturesGeoJsonQuery, FeaturesQuery, IncidentEventsQuery,
    IncidentProductsQuery, IncidentsQuery, ProductsQuery, TimeseriesAggregateHttpQuery,
};
pub use state::{ApiArchiveStatus, ApiServices, HttpServerOptions};
pub(crate) use state::{AppState, ClientGuard};
pub(crate) use urls::{
    API_PREFIX, OPENAPI_AUTH_SCHEME_NAME, OPENAPI_JSON_PATH, archive_product_raw_url,
    archive_product_url,
};

#[cfg(test)]
mod tests;
