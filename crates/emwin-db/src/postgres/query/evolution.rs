//! Compare evidence per incident, geography and topic, never across a missing classification.
use super::{IncidentKey, PersistResult};
use crate::postgres::{EnrichmentReview, EnrichmentRevision};
use chrono::{DateTime, Utc};
use emwin_service::{
    ArchivedProductSummary, NarrativeChange as Change, NarrativeEvidence as Evidence,
    NarrativeTopic, WarningEvolution,
};
use sqlx::{PgConnection, Row};
use std::collections::BTreeMap;

/// Missing or inconsistent evidence breaks the chain rather than implying absence.
enum Mention {
    /// Confident absence from this bulletin.
    Absent,
    /// A verified assertion or withdrawal.
    Explicit(Evidence, bool),
    /// Missing classification or abstention.
    Gap,
}

/// Keep the last explicit evidence across confident omissions only.
#[derive(Default)]
struct History {
    /// Previous validity, for elapsed boundaries.
    end: Option<DateTime<Utc>>,
    /// Last assertion or explicit withdrawal in this scope.
    last: Option<Evidence>,
    /// Distinguish an initial observation from a known omission.
    comparable: bool,
    /// Whether the previous explicit source withdrew the statement.
    ended: bool,
    /// Emit at most one omission per run of absent statements.
    just_affirmed: bool,
}

impl History {
    /// Evaluate the current bulletin before applying any terminal reset.
    fn advance(
        &mut self,
        row: &sqlx::postgres::PgRow,
        issued: i64,
        topic: NarrativeTopic,
    ) -> Option<WarningEvolution> {
        // The source row, not a model answer, controls continuity.
        let new = row.get::<&str, _>("action") == "NEW";
        // Announced expirations can still be active at issue time.
        let terminal = row.get::<&str, _>("source_status") != "active";
        // Remember validity even when a classification is missing.
        let end = row.get("end_utc");
        if new || self.end.is_some_and(|time| time.timestamp() < issued) {
            *self = Self::default();
        }
        self.end = end;
        // Distinguish an initial continuation from a known official opening.
        let history_incomplete = !new && !self.comparable;
        // Preserve the earlier passage even when the current report omits it.
        let previous_evidence = self.last.clone();
        // An unknown breaks continuity, including any earlier affirmative source.
        let change = match mention(row, topic).unwrap_or(Mention::Gap) {
            Mention::Gap => {
                *self = Self {
                    end,
                    ..Self::default()
                };
                None
            }
            Mention::Absent => {
                // Confident absence restores a known baseline after a gap.
                let omitted = self.just_affirmed;
                self.just_affirmed = false;
                self.comparable = true;
                omitted.then_some(Change::Omitted)
            }
            Mention::Explicit(evidence, ended) => {
                // Reappearance after omission is not a new event.
                let change = if ended {
                    Change::ExplicitlyEnded
                } else if !self.comparable {
                    Change::FirstSeen
                } else if self.last.is_some() && !self.ended {
                    Change::Repeated
                } else {
                    Change::Introduced
                };
                self.last = Some(evidence);
                self.ended = ended;
                self.just_affirmed = !ended;
                self.comparable = true;
                Some(change)
            }
        };
        // Omission evidence lives only in the preceding source.
        let result = change.map(|change| WarningEvolution {
            topic,
            change,
            segment_index: row
                .get::<Option<i32>, _>("segment_index")
                .unwrap_or_default(),
            ugc_codes: Vec::new(),
            history_incomplete,
            previous_evidence,
            current_evidence: if change == Change::Omitted {
                None
            } else {
                self.last.clone()
            },
        });
        if terminal {
            *self = Self::default();
        }
        result
    }
}

/// Require a matching verified paragraph before exposing either explicit state.
fn mention(row: &sqlx::postgres::PgRow, topic: NarrativeTopic) -> Option<Mention> {
    // Read optional model data defensively without affecting required official fields.
    let finding: serde_json::Value = row.try_get("finding").ok()?;
    // An omission concerns the confirmed observation, not a forecast or the end of a hazard.
    let value = finding["value"].as_str()?;
    if value == "not_mentioned" && finding["answer"]["choice"] == "none" {
        return Some(Mention::Absent);
    }
    if matches!(value, "anticipated" | "conditional")
        && row.try_get::<&str, _>("profile").ok()? == "ff-w-v1"
        && topic == NarrativeTopic::Flooding
        && finding["answer"]["choice"] == value
        && finding["answer"]["confidence"] == finding["score"]
    {
        return Some(Mention::Absent);
    }
    if !matches!(value, "affirmed" | "explicitly_ended") || finding["answer"]["choice"] != value {
        return None;
    }
    // A stored source must correspond to the selected paragraph.
    let passage = &finding["evidence"];
    // Keep the model-local identifier alongside the original wording.
    let id = passage["paragraph_id"].as_str()?;
    if id.is_empty() || finding["selection"]["choice"] != id {
        return None;
    }
    Some(Mention::Explicit(
        Evidence {
            product_id: row.get("product_id"),
            segment_index: row.try_get("segment_index").ok()?,
            source_timestamp_utc: row.get("source_timestamp_utc"),
            paragraph_id: id.into(),
            text: passage["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())?
                .into(),
            confidence_percent: row
                .try_get::<i32, _>("confidence_percent")
                .ok()?
                .try_into()
                .ok()?,
            profile: row.try_get("profile").ok()?,
            model: row.try_get("model").ok()?,
            content_sha256: row.try_get("content_sha256").ok()?,
            pack_sha256: row.try_get("pack_sha256").ok()?,
        },
        value == "explicitly_ended",
    ))
}

/// Read all predecessors through the page tail once, with no context or sibling limit.
pub(super) async fn compare_narratives(
    conn: &mut PgConnection,
    key: &IncidentKey,
    items: &mut [ArchivedProductSummary],
) -> PersistResult<()> {
    // Never compare different profile families under an incident key.
    let Some(tail) = items.last() else {
        return Ok(());
    };
    if key.significance != "W" || !matches!(key.phenomena.as_str(), "FF" | "SV" | "TO") {
        return Ok(());
    }
    // Start with publications so an empty release list skips the history scan.
    let rows=sqlx::query("SELECT h.*,pub.topic,e.finding,e.model,e.profile,e.content_sha256,e.pack_sha256,e.confidence_percent
        FROM enrichment_publications pub CROSS JOIN LATERAL (
          SELECT DISTINCT ON (source_timestamp_utc,product_id,ugc_code) source_timestamp_utc,product_id,ugc_code,
                 segment_index,action,source_status,end_utc
          FROM incident_area_history WHERE office=$1 AND phenomena=$2 AND significance=$3 AND etn=$4 AND event_year=$5
            AND (source_timestamp_utc,product_id)<=($6,$7)
          ORDER BY source_timestamp_utc,product_id,ugc_code,segment_index DESC NULLS LAST
        ) h LEFT JOIN published_enrichment e ON e.product_id=h.product_id AND e.source_index=h.segment_index
           AND e.topic=pub.topic AND e.profile=pub.profile
        WHERE pub.profile=lower($2)||'-w-v1'
        ORDER BY h.source_timestamp_utc,h.product_id,h.segment_index NULLS FIRST,pub.topic,h.ugc_code")
        .bind(&key.office).bind(&key.phenomena).bind(&key.significance).bind(key.etn).bind(key.event_year).bind(tail.source_timestamp_utc).bind(tail.product_id).fetch_all(conn).await?;
    // Partition within the full key already bound by SQL.
    let mut histories = BTreeMap::<(Option<String>, NarrativeTopic), History>::new();
    for row in rows {
        // An unrecognized publication must not alter official results.
        let Ok(topic) =
            serde_json::from_value::<NarrativeTopic>(serde_json::Value::String(row.get("topic")))
        else {
            continue;
        };
        // Null UGC is its own scope and is never a wildcard.
        let area: Option<String> = row.get("ugc_code");
        // Resolve ties by archive ID after ordering by source timestamp.
        let issued: i64 = row.get("source_timestamp_utc");
        // Keep rows without a published classification as gaps.
        let history = histories.entry((area.clone(), topic)).or_default();
        // Missing segment indexes cannot carry evidence or produce a timeline item.
        let Some(event) = history.advance(&row, issued, topic) else {
            continue;
        };
        // Use earlier pages only as comparison input.
        let Ok(index) = items
            .binary_search_by_key(&(issued, row.get::<i64, _>("product_id")), |item| {
                (item.source_timestamp_utc, item.product_id)
            })
        else {
            continue;
        };
        group_change(&mut items[index].warning_evolution, event, area);
    }
    Ok(())
}

/// Merge only areas with identical changes and evidence in either the preview or the public timeline.
fn group_change(
    events: &mut Vec<WarningEvolution>,
    mut event: WarningEvolution,
    area: Option<String>,
) {
    if let Some(code) = area {
        if let Some(same) = events.iter_mut().find(|e| {
            !e.ugc_codes.is_empty()
                && e.topic == event.topic
                && e.segment_index == event.segment_index
                && e.change == event.change
                && e.history_incomplete == event.history_incomplete
                && e.current_evidence == event.current_evidence
                && e.previous_evidence == event.previous_evidence
        }) {
            same.ugc_codes.push(code);
            return;
        }
        event.ugc_codes.push(code);
    }
    events.push(event);
}

/// Use the public comparison rules with exactly one candidate revision, never a temporary publication.
pub(in crate::postgres) async fn preview_narratives(
    conn: &mut PgConnection,
    revision: &EnrichmentRevision,
    items: &mut [EnrichmentReview],
) -> PersistResult<()> {
    // Only warning topics reach this path.
    let topic: NarrativeTopic =
        serde_json::from_value(serde_json::Value::String(revision.topic.clone()))?;
    // Fetch all earlier sources for the incidents on this page, including unclassified gaps.
    let rows = sqlx::query(include_str!("preview_narratives.sql"))
        .bind(&revision.profile)
        .bind(&revision.model)
        .bind(&revision.pack_sha256)
        .bind(&revision.topic)
        .bind(items.iter().map(|i| i.product_id).collect::<Vec<_>>())
        .bind(items.iter().map(|i| i.source_index).collect::<Vec<_>>())
        .fetch_all(conn)
        .await?;
    // The same topic and county can appear in several unrelated warnings on a review page.
    let mut histories = BTreeMap::<(IncidentKey, Option<String>), History>::new();
    for row in rows {
        // Use the event year resolved by the archive rather than the issue year.
        let key = IncidentKey {
            office: row.get("office"),
            phenomena: row.get("phenomena"),
            significance: row.get("significance"),
            etn: row.get("etn"),
            event_year: row.get("event_year"),
        };
        // Null county codes are distinct from every named area.
        let area: Option<String> = row.get("ugc_code");
        // Advance through all earlier bulletins even when the page starts in the middle.
        let event = histories
            .entry((key.clone(), area.clone()))
            .or_default()
            .advance(&row, row.get("source_timestamp_utc"), topic);
        // The archive can include older unindexed segments as gaps only.
        let Some(segment) = row.get::<Option<i32>, _>("segment_index") else {
            continue;
        };
        // Match both keys so a sibling segment cannot inherit evidence from this one.
        if let Ok(index) = items
            .binary_search_by_key(&(row.get::<i64, _>("product_id"), segment), |item| {
                (item.product_id, item.source_index)
            })
        {
            items[index].incident = Some(key);
            if let Some(event) = event {
                group_change(&mut items[index].warning_evolution, event, area);
            }
        }
    }
    Ok(())
}
