//! Shared archive query contracts and helpers.
//!
//! This module defines the stable service-facing query/input/output types used across adapters.
//! Storage-specific row mapping and parser-backed metadata construction belong in implementation
//! crates such as `emwin-db` and `emwin-live`.

/// Optional published evidence remains independent of canonical archive data.
mod enrichment;
pub use enrichment::{
    LsrEnrichment, LsrLabel, NarrativeChange, NarrativeEvidence, NarrativeTopic, WarningEvolution,
};
mod models;
mod query;
mod service;
/// Operational snapshots and rolling activity.
mod situation;
pub use situation::{
    PointContext, PointContextQuery, SituationBounds, SituationFeature, SituationHotspot,
    SituationHotspotsQuery, SituationLayer, SituationLayerQuery, SituationSummary,
    SituationSummaryQuery,
};

pub use models::{
    AggregateCompleteness, ArchivedFeature, ArchivedIssue, ArchivedPayload, ArchivedProductDetail,
    ArchivedProductSummary, CellAggregateBucket, CellAggregateResult, ChangeFacts, ChangeReason,
    ContextEntry, CycloneIdentity, FacetAggregateBucket, FacetAggregateResult, FirstObservation,
    IncidentAreaChange, IncidentChange, IncidentChangeAction, IncidentChangeTrigger,
    IncidentCleanupResult, IncidentContext, IncidentDetail, IncidentSummary, MotionLink,
    PaginatedResponse, ScopeFacts, TimeseriesAggregateBucket, TimeseriesAggregateResult,
};
pub use query::{
    ArchiveFilterInput, ArchivedIssueCursor, ArchivedIssueListQuery, CellAggregateQuery,
    CellMeasure, FacetAggregateQuery, FacetDimension, FeatureCursor, FeatureKind, FeatureListQuery,
    IncidentCursor, IncidentKey, IncidentListQuery, IncidentProductsCursor, IncidentProductsQuery,
    ProductCursor, ProductListQuery, TimeseriesAggregateQuery, TimeseriesBucket, TimeseriesMeasure,
    build_cell_aggregate_query, build_facet_aggregate_query, build_feature_list_query,
    build_timeseries_aggregate_query, decode_optional_cursor, encode_cursor, parse_archive_bool,
};
pub use service::{ArchiveQueryService, BoxFuture};
