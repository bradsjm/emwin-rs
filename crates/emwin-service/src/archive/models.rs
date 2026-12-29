#![allow(missing_docs)]

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// Stable paginated response envelope used by archive query APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PaginatedResponse<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// Change action emitted when the incident projection mutates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IncidentChangeAction {
    Created,
    Updated,
}

/// Source that triggered an incident change notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IncidentChangeTrigger {
    Persist,
    Cleanup,
}

/// Result returned after incident cleanup expires active rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentCleanupResult {
    pub expired_count: u64,
}

/// Frozen source values for one scope. None denotes unscoped evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ScopeFacts {
    /// Affected area.
    pub ugc_code: Option<String>,
    /// Lifecycle state.
    pub source_status: String,
    /// Explicit beginning.
    pub start_utc: Option<DateTime<Utc>>,
    /// Scheduled ending.
    pub end_utc: Option<DateTime<Utc>>,
    /// Affirmative or explicitly withdrawn emergency.
    pub emergency: Option<bool>,
    /// Reported damage level.
    pub damage_threat: Option<String>,
}

/// Material reasons shared by matching and notification templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeReason {
    /// First observation in this archive, not necessarily a new issuance.
    Created,
    /// Newly covered scope.
    CoverageAdded,
    /// Removed scope.
    CoverageRemoved,
    /// New validity interval.
    ValidityChanged,
    /// End of the incident.
    Terminal,
    /// Emergency declaration.
    EmergencyEntered,
    /// Explicit end of an emergency.
    EmergencyExited,
    /// Increased damage threat.
    ThreatIncreased,
    /// Lower damage threat.
    ThreatDecreased,
}

/// What the official actions describe when this archive first sees an incident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FirstObservation {
    /// The office issued a new event.
    NewIssuance,
    /// The archive joined an existing event at a continuation.
    ExistingDiscovered,
    /// The office extended the duration or expanded the area.
    ExistingUpdated,
    /// The office announced expiration, possibly before the scheduled end.
    ExpirationAnnounced,
    /// The office cancelled the event.
    Cancelled,
    /// The office upgraded the event.
    Upgraded,
    /// The matching actions cannot share a single description.
    Mixed,
}

impl FirstObservation {
    /// Combine all operational segments without giving the last printed action precedence.
    pub fn from_actions<'a>(actions: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        // Leave missing or unrecognized evidence unclassified.
        let mut result = None;
        for action in actions {
            // An extension updates an existing event even if other areas only continue.
            let next = match action {
                "NEW" => Self::NewIssuance,
                "CON" => Self::ExistingDiscovered,
                "EXT" | "EXA" | "EXB" => Self::ExistingUpdated,
                "EXP" => Self::ExpirationAnnounced,
                "CAN" => Self::Cancelled,
                "UPG" => Self::Upgraded,
                _ => return None,
            };
            result = Some(match (result, next) {
                (None, value) => value,
                (Some(prior), value) if prior == value => value,
                (Some(Self::ExistingDiscovered), Self::ExistingUpdated)
                | (Some(Self::ExistingUpdated), Self::ExistingDiscovered) => Self::ExistingUpdated,
                _ => Self::Mixed,
            });
        }
        result
    }
}

/// Only changed scopes appear in these immutable snapshots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ChangeFacts {
    /// Official meaning when the archive creates this incident, if all matching actions are known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_observation: Option<FirstObservation>,
    /// Distinct changes, including incident-level transitions.
    pub reasons: std::collections::BTreeSet<ChangeReason>,
    /// Previous evidence.
    pub previous: Vec<ScopeFacts>,
    /// Replacement evidence.
    pub current: Vec<ScopeFacts>,
}

impl ChangeFacts {
    /// Compare winning scopes without using product IDs or bulletin wording.
    pub fn compare(created: bool, previous: Vec<ScopeFacts>, current: Vec<ScopeFacts>) -> Self {
        // Index both snapshots by the same optional UGC.
        let mut pairs = std::collections::BTreeMap::new();
        for prior in previous {
            // A null key represents an unscoped warning.
            let key = prior.ugc_code.clone();
            pairs.insert(key, (Some(prior), None));
        }
        for next in current {
            // Preserve the complete source value for templates.
            let key = next.ugc_code.clone();
            pairs.entry(key).or_default().1 = Some(next);
        }
        // Rank explicit levels only. Missing tags are not downgrades.
        let rank = |s: &ScopeFacts| {
            ["SIGNIFICANT", "CONSIDERABLE", "DESTRUCTIVE", "CATASTROPHIC"]
                .iter()
                .position(|v| Some(*v) == s.damage_threat.as_deref())
        };
        // Accumulate each material scope once.
        let mut facts = Self::default();
        if created {
            facts.reasons.insert(ChangeReason::Created);
        }
        // Determine the incident-level terminal transition independently of the last action.
        let active = |s: &&ScopeFacts| s.source_status == "active";
        // Preserve the prior and new rollup separately.
        let mut was_active = false;
        // Track surviving active areas.
        let mut is_active = false;
        for (before, after) in pairs.into_values() {
            // Compare only active scopes for severity and validity.
            let old = before.as_ref().filter(active);
            // A terminal transition carries no new hazard.
            let new = after.as_ref().filter(active);
            was_active |= old.is_some();
            is_active |= new.is_some();
            // Keep identical reasons from distinct scopes.
            let mut reasons = std::collections::BTreeSet::new();
            if old.is_some() && new.is_none() {
                reasons.insert(ChangeReason::CoverageRemoved);
            }
            if let Some(n) = new {
                if let Some(o) = old {
                    if o.end_utc != n.end_utc
                        || (n.start_utc.is_some()
                            && o.start_utc.is_some()
                            && o.start_utc != n.start_utc)
                    {
                        reasons.insert(ChangeReason::ValidityChanged);
                    }
                } else if !created {
                    reasons.insert(ChangeReason::CoverageAdded);
                }
                match (old.and_then(|s| s.emergency), n.emergency) {
                    (Some(true), Some(false)) => {
                        reasons.insert(ChangeReason::EmergencyExited);
                    }
                    (None | Some(false), Some(true)) => {
                        reasons.insert(ChangeReason::EmergencyEntered);
                    }
                    _ => {}
                }
                if let Some(level) = rank(n) {
                    match old.and_then(rank) {
                        Some(prior) if level < prior => {
                            reasons.insert(ChangeReason::ThreatDecreased);
                        }
                        Some(prior) if level == prior => {}
                        None if level == 0 => {}
                        _ => {
                            reasons.insert(ChangeReason::ThreatIncreased);
                        }
                    }
                }
            }
            if created || !reasons.is_empty() {
                facts.reasons.extend(reasons);
                facts.previous.extend(before);
                facts.current.extend(after);
            }
        }
        if was_active && !is_active {
            facts.reasons.insert(ChangeReason::Terminal);
        }
        facts
    }

    /// Only new danger can override cooldown.
    pub fn escalated(&self) -> bool {
        self.reasons.contains(&ChangeReason::EmergencyEntered)
            || self.reasons.contains(&ChangeReason::ThreatIncreased)
    }
}

/// Incident change event delivered to subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IncidentChange {
    /// Immutable material change evidence.
    pub change_facts_v1: Option<ChangeFacts>,
    pub action: IncidentChangeAction,
    pub trigger: IncidentChangeTrigger,
    pub incident: IncidentSummary,
}

/// Context known by the requested instant.
#[derive(Debug, Serialize, ToSchema)]
pub struct IncidentContext {
    /// Verified membership only.
    pub cyclone: Option<CycloneIdentity>,
    /// Newest entries in chronological order.
    pub timeline: Vec<ContextEntry>,
    /// One-hop suggestions, not storm identity.
    pub possible_links: Vec<MotionLink>,
    /// At least one list exceeded its cap.
    pub truncated: bool,
}

/// One operational bulletin per child incident.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ContextEntry {
    /// Archive product key.
    pub product_id: i64,
    /// Issue time in Unix seconds.
    pub source_timestamp_utc: i64,
    /// Independent official identity.
    pub incident: super::IncidentKey,
    /// Rollup at publication.
    pub status: String,
    /// Source VTEC action.
    pub action: String,
}

/// Reported motion consistent with another warning.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MotionLink {
    /// Suggested warning, never a merged identity.
    pub incident: super::IncidentKey,
    /// Selected warning report.
    pub source_utc: DateTime<Utc>,
    /// Other warning report.
    pub target_utc: DateTime<Utc>,
    /// Projected position error in metres.
    pub separation_m: f64,
}

/// Verified cyclone from a local warning statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CycloneIdentity {
    /// Official basin, number and year.
    pub id: String,
    /// Source name, not a matching key.
    pub name: String,
}

/// Summary row for one active or historical incident.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IncidentSummary {
    /// Explicit emergency declaration or lower-level update.
    pub emergency: Option<bool>,
    /// Printed damage level.
    pub damage_threat: Option<String>,
    /// Verified local advisory identity.
    pub cyclone: Option<CycloneIdentity>,
    /// UTC issue year of the originating event.
    pub event_year: i32,
    pub office: String,
    pub phenomena: String,
    pub significance: String,
    pub etn: i64,
    pub current_status: String,
    pub latest_vtec_action: String,
    pub issued_at: DateTime<Utc>,
    pub start_utc: Option<DateTime<Utc>>,
    pub end_utc: Option<DateTime<Utc>>,
    pub last_updated_at: DateTime<Utc>,
    pub first_product_id: i64,
    pub latest_product_id: i64,
    pub latest_product_timestamp_utc: DateTime<Utc>,
}

pub type IncidentDetail = IncidentSummary;

/// One source segment's action for an area in the selected incident timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IncidentAreaChange {
    /// Explicit emergency declaration or lower-level update.
    pub emergency: Option<bool>,
    /// Printed damage level.
    pub damage_threat: Option<String>,
    /// Verified local advisory identity.
    pub cyclone: Option<CycloneIdentity>,
    /// Preserve source order and the link to the product body.
    pub segment_index: Option<i32>,
    /// A missing UGC means no area was specified.
    pub ugc_code: Option<String>,
    /// Original VTEC action.
    pub action: String,
    /// Effective lifecycle state after the action.
    pub source_status: String,
    /// Start of validity, when supplied.
    pub start_utc: Option<DateTime<Utc>>,
    /// End of validity, independent of the UGC purge time.
    pub end_utc: Option<DateTime<Utc>>,
}

/// Archive summary row for one persisted product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ArchivedProductSummary {
    /// Retrospective narrative changes only on a scoped incident page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warning_evolution: Vec<super::WarningEvolution>,
    /// Include only the requested incident's area transitions on timeline pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub area_changes: Vec<IncidentAreaChange>,
    pub product_id: i64,
    pub filename: String,
    pub source_timestamp_utc: i64,
    pub ingested_at: DateTime<Utc>,
    pub source_receiver: String,
    pub source_message_id: Option<String>,
    pub size_bytes: i64,
    pub has_metadata_sidecar: bool,
    pub source: String,
    pub family: Option<String>,
    pub artifact_kind: Option<String>,
    pub title: Option<String>,
    pub container: String,
    pub pil: Option<String>,
    pub wmo_prefix: Option<String>,
    pub bbb_kind: Option<String>,
    pub office_code: Option<String>,
    pub office_city: Option<String>,
    pub office_state: Option<String>,
    pub header_kind: Option<String>,
    pub ttaaii: Option<String>,
    pub cccc: Option<String>,
    pub ddhhmm: Option<String>,
    pub bbb: Option<String>,
    pub afos: Option<String>,
    pub has_body: bool,
    pub has_artifact: bool,
    pub has_issues: bool,
    pub has_vtec: bool,
    pub has_ugc: bool,
    pub has_hvtec: bool,
    pub has_latlon: bool,
    pub has_time_mot_loc: bool,
    pub has_wind_hail: bool,
    pub vtec_count: i32,
    pub ugc_count: i32,
    pub hvtec_count: i32,
    pub latlon_count: i32,
    pub time_mot_loc_count: i32,
    pub wind_hail_count: i32,
    pub issue_count: i32,
}

/// Archive detail row for one persisted product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ArchivedProductDetail {
    /// Optional report-level findings with independent source references.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lsr_enrichment: Vec<super::LsrEnrichment>,
    #[serde(flatten)]
    pub summary: ArchivedProductSummary,
    pub payload_location: Option<String>,
    pub metadata_location: Option<String>,
    #[schema(value_type = Object)]
    pub product_json: Value,
}

/// Raw payload bytes returned from archive storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedPayload {
    pub filename: String,
    pub bytes: Vec<u8>,
}

/// Persisted parse/QC issue record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ArchivedIssue {
    pub id: i64,
    pub product_id: i64,
    pub kind: String,
    pub code: String,
    pub message: String,
    pub line: Option<String>,
}

/// Archive spatial feature record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ArchivedFeature {
    pub feature_id: String,
    pub feature_kind: super::query::FeatureKind,
    pub product_id: i64,
    pub source_timestamp_utc: i64,
    pub geometry: Value,
    pub properties: Value,
}

/// One bucket in a facet aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FacetAggregateBucket {
    pub value: String,
    pub count: i64,
}

/// One bucket in a timeseries aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TimeseriesAggregateBucket {
    pub bucket_start: DateTime<Utc>,
    pub bucket_end: DateTime<Utc>,
    pub count: i64,
}

/// One bucket in a cell aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CellAggregateBucket {
    pub cell: String,
    pub count: i64,
}

/// Aggregate completeness metadata shared across aggregate endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AggregateCompleteness {
    pub partial: bool,
    pub approximate: bool,
    pub reason: Option<String>,
}

impl AggregateCompleteness {
    pub const fn exact() -> Self {
        Self {
            partial: false,
            approximate: false,
            reason: None,
        }
    }
}

/// Facet aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FacetAggregateResult {
    pub completeness: AggregateCompleteness,
    pub items: Vec<FacetAggregateBucket>,
}

/// Timeseries aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TimeseriesAggregateResult {
    pub completeness: AggregateCompleteness,
    pub items: Vec<TimeseriesAggregateBucket>,
}

/// Cell aggregate response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CellAggregateResult {
    pub completeness: AggregateCompleteness,
    pub items: Vec<CellAggregateBucket>,
}

#[cfg(test)]
mod tests {
    use super::{ChangeFacts, ChangeReason, FirstObservation, ScopeFacts};

    #[test]
    fn first_observation_describes_the_bulletin_not_archive_creation() {
        for (actions, expected) in [
            ("NEW", "new_issuance"),
            ("CON", "existing_discovered"),
            ("EXT", "existing_updated"),
            ("EXA", "existing_updated"),
            ("EXB", "existing_updated"),
            ("CON EXB CON", "existing_updated"),
            ("EXA EXT CON", "existing_updated"),
            ("EXP EXP", "expiration_announced"),
            ("CAN", "cancelled"),
            ("UPG", "upgraded"),
            ("CAN CON", "mixed"),
            ("NEW EXP NEW", "mixed"),
        ] {
            let meaning = FirstObservation::from_actions(actions.split_whitespace());
            assert_eq!(
                serde_json::to_value(meaning).unwrap(),
                expected,
                "{actions}"
            );
            assert_eq!(
                FirstObservation::from_actions(actions.split_whitespace().rev()),
                meaning
            );
        }
        for actions in ["", "COR", "NEW COR", "CAN CON UNK"] {
            assert_eq!(
                FirstObservation::from_actions(actions.split_whitespace()),
                None
            );
        }
        let legacy = serde_json::json!({"reasons":["created"],"previous":[],"current":[]});
        let facts: ChangeFacts = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(facts).unwrap(), legacy);
    }

    #[test]
    fn material_changes_are_local_to_the_affected_scope() {
        let mut scope = ScopeFacts {
            ugc_code: Some("TXC265".into()),
            source_status: "active".into(),
            start_utc: Some("2025-07-04T06:14:00Z".parse().unwrap()),
            end_utc: Some("2025-07-04T12:00:00Z".parse().unwrap()),
            emergency: Some(true),
            damage_threat: Some("CATASTROPHIC".into()),
        };
        let sibling = ScopeFacts {
            ugc_code: Some("TXC019".into()),
            ..scope.clone()
        };
        let compare = |prior: &ScopeFacts, next: ScopeFacts| {
            ChangeFacts::compare(
                false,
                vec![prior.clone(), sibling.clone()],
                vec![sibling.clone(), next],
            )
        };
        for (next, reason) in [
            (
                ScopeFacts {
                    emergency: Some(false),
                    ..scope.clone()
                },
                ChangeReason::EmergencyExited,
            ),
            (
                ScopeFacts {
                    damage_threat: Some("CONSIDERABLE".into()),
                    ..scope.clone()
                },
                ChangeReason::ThreatDecreased,
            ),
            (
                ScopeFacts {
                    source_status: "cancelled".into(),
                    ..scope.clone()
                },
                ChangeReason::CoverageRemoved,
            ),
        ] {
            let facts = compare(&scope, next.clone());
            assert_eq!(facts.reasons, [reason].into());
            assert_eq!(facts.previous, [scope.clone()]);
            assert_eq!(facts.current, [next]);
            assert!(!facts.escalated());
        }
        let omitted = ScopeFacts {
            start_utc: None,
            emergency: None,
            damage_threat: None,
            ..scope.clone()
        };
        assert!(compare(&scope, omitted).reasons.is_empty());
        scope.emergency = None;
        scope.damage_threat = Some("SIGNIFICANT".into());
        let added = ChangeFacts::compare(false, vec![], vec![scope.clone()]);
        assert_eq!(added.reasons, [ChangeReason::CoverageAdded].into());
        assert!(!added.escalated());
        let ended = ChangeFacts::compare(false, vec![scope], vec![]);
        assert_eq!(
            ended.reasons,
            [ChangeReason::CoverageRemoved, ChangeReason::Terminal].into()
        );
    }
}
