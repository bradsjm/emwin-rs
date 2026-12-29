//! Published retrospective classifications, separate from official warning facts.
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Narrative categories evaluated within a warning profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NarrativeTopic {
    /// Reported flooding.
    Flooding,
    /// Explicitly flooded crossings.
    FloodedCrossings,
    /// Reported rescue operations.
    Rescues,
    /// Direction to move to higher ground.
    HigherGround,
    /// Safety guidance for campers or hikers.
    CamperGuidance,
    /// Explicit mandatory order.
    EvacuationOrder,
    /// Actual storm damage.
    ReportedDamage,
    /// Immediate shelter instruction.
    ShelterNow,
}

/// Changes describe the bulletin text, not inferred changes in the weather.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NarrativeChange {
    /// No comparable prior statement.
    FirstSeen,
    /// Introduced after absence or withdrawal.
    Introduced,
    /// Affirmed after an earlier affirmative report.
    Repeated,
    /// Missing from the current text, not necessarily resolved.
    Omitted,
    /// The author explicitly ended the condition or withdrew the instruction.
    ExplicitlyEnded,
}

/// One verifiable paragraph, with immutable classification provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NarrativeEvidence {
    /// Archive identity.
    pub product_id: i64,
    /// Accepted event segment.
    pub segment_index: i32,
    /// Issue timestamp in UTC seconds.
    pub source_timestamp_utc: i64,
    /// Local paragraph identifier.
    pub paragraph_id: String,
    /// Verbatim conditioned passage.
    pub text: String,
    /// Confidence in the classification, never hazard probability.
    pub confidence_percent: u8,
    /// Versioned hazard profile.
    pub profile: String,
    /// Exact provider version.
    pub model: String,
    /// Question pack digest.
    pub pack_sha256: String,
    /// Original bytes digest.
    pub content_sha256: String,
}

/// One comparison for scopes with identical sources and outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WarningEvolution {
    /// Subject of this change.
    pub topic: NarrativeTopic,
    /// Relationship to earlier evidence.
    pub change: NarrativeChange,
    /// Current segment index even for omissions.
    pub segment_index: i32,
    /// Covered areas, empty for a segment without a UGC.
    pub ugc_codes: Vec<String>,
    /// A missing predecessor limits interpretation.
    pub history_incomplete: bool,
    /// Evidence in this bulletin, absent for omissions.
    pub current_evidence: Option<NarrativeEvidence>,
    /// Last explicit passage in the comparable history.
    pub previous_evidence: Option<NarrativeEvidence>,
}

/// Positive report findings accepted by the LSR layer selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LsrLabel {
    /// Tree damage.
    TreeDamage,
    /// Building damage.
    BuildingDamage,
    /// Power equipment damage.
    PowerEquipmentDamage,
    /// Power outage.
    PowerOutage,
    /// Human harm.
    HumanHarm,
    /// Delayed report.
    DelayedReport,
    /// Estimated time.
    EstimatedTime,
    /// Road closed.
    RoadClosed,
    /// Road obstructed.
    RoadObstructed,
    /// Road water.
    RoadWater,
    /// Road hazardous surface.
    RoadHazardousSurface,
}

/// One published impact, keyed to the original report rather than the map order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LsrEnrichment {
    /// Original report index in the parsed bulletin.
    pub source_index: i32,
    /// Supported finding.
    pub label: LsrLabel,
    /// Rounded classification confidence, not event likelihood.
    pub confidence_percent: u8,
    /// Versioned question profile.
    pub profile: String,
    /// Pinned model name.
    pub model: String,
    /// Question pack digest.
    pub pack_sha256: String,
    /// Bulletin content digest.
    pub content_sha256: String,
}
