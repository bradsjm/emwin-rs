#![allow(missing_docs)]

pub use emwin_parser::{
    ExtractionMetrics, ExtractionOutcome, ExtractionQuality, FamilyExtractionMetrics,
};

use crate::archive::IncidentChange;
use crate::metadata::CompletedFileMetadata;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::SystemTime;
use utoipa::ToSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Qbt,
    WxWire {
        message_id: String,
        subject: String,
        #[schema(value_type = String, format = DateTime)]
        delay_stamp_utc: Option<SystemTime>,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReceiverFrame {
    #[schema(example = "qbt")]
    pub receiver: String,
    #[schema(example = "server_list")]
    pub event_name: String,
    #[schema(value_type = Object)]
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct RetainedFile {
    pub data: Bytes,
    pub completed_at: SystemTime,
    pub metadata: CompletedFileMetadata,
}

#[derive(Debug, Clone)]
pub struct LiveBroadcastEvent {
    pub id: u64,
    pub kind: LiveEventKind,
}

/// Broadcast emitted when incidents change or source events are lost.
#[derive(Debug, Clone)]
pub enum IncidentBroadcastEvent {
    /// A committed incident projection change with a stream-local identifier.
    Change {
        /// Identifier assigned only to changes.
        id: u64,
        /// Committed incident projection change.
        change: Box<IncidentChange>,
    },
    /// Upstream loss with the number of dropped source changes.
    Lagged {
        /// Number of source changes dropped before fanout.
        dropped: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "receiver", rename_all = "snake_case")]
pub enum LiveTelemetry {
    Unavailable,
    #[schema(value_type = Object)]
    Qbt(Value),
    #[schema(value_type = Object)]
    WxWire(Value),
}

#[derive(Debug, Clone)]
pub enum LiveEventKind {
    Connected { endpoint: String },
    Disconnected,
    ReceiverFrame(ReceiverFrame),
    ProductAvailable(Box<CompletedFileMetadata>),
    Telemetry(LiveTelemetry),
    Error { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PersistenceStats {
    /// Requests refused because admission was closed.
    pub rejected_total: u64,
    /// Failures where the commit outcome is unknown.
    pub unconfirmed_commit_total: u64,
    pub queue_len: usize,
    pub queue_capacity: usize,
    pub enqueued_total: u64,
    pub evicted_total: u64,
    pub persisted_total: u64,
    pub failed_total: u64,
    pub retry_exhausted_total: u64,
    pub stale_dropped_total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProcessingStats {
    /// Requests refused because admission was closed.
    pub rejected_total: u64,
    pub queue_len: usize,
    pub queue_capacity: usize,
    pub enqueued_total: u64,
    pub evicted_total: u64,
    pub completed_total: u64,
    pub failed_total: u64,
}

/// Progress on the current receiver connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FeedFreshness {
    /// Slowest required stage in the current session.
    pub state: String,
    /// Seconds since receipt of an assembled product.
    pub received_ago_secs: Option<u64>,
    /// Seconds since successful processing.
    pub processed_ago_secs: Option<u64>,
    /// Seconds since confirmed persistence.
    pub persisted_ago_secs: Option<u64>,
    /// Distinguishes disabled storage from a missing write.
    pub persistence_enabled: bool,
}

/// Runtime counters and current progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LiveStatsSnapshot {
    /// Progress since the latest connection.
    pub freshness: FeedFreshness,
    pub uptime_secs: u64,
    pub data_blocks_total: u64,
    pub active_servers: usize,
    pub retained_files: usize,
    pub upstream_endpoint: Option<String>,
    pub processing: ProcessingStats,
    pub persistence: Option<PersistenceStats>,
    /// Bounded extraction quality counters grouped by parser family.
    #[schema(value_type = Object)]
    pub extraction: ExtractionMetrics,
}
