//! Validate situation requests before querying the archive.

use super::{FacetAggregateBucket, IncidentKey, query::validate_archive_spatial_inputs};
use crate::{ServiceError, ServiceResult};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// Validated position and two instants; never include user coordinates in diagnostics.
pub struct PointContextQuery {
    /// North-positive degrees.
    pub lat: f64,
    /// East-positive degrees.
    pub lon: f64,
    /// Earlier instant.
    pub since: DateTime<Utc>,
    /// Later instant.
    pub at: DateTime<Utc>,
}
impl PointContextQuery {
    /// Reject invalid inputs before opening a database transaction.
    pub fn new(
        lat: f64,
        lon: f64,
        at: DateTime<Utc>,
        since: Option<DateTime<Utc>>,
    ) -> ServiceResult<Self> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return Err(ServiceError::invalid_argument(
                "Invalid latitude or longitude.",
            ));
        }
        // Resolve the rolling window relative to the supplied clock.
        let since = since
            .or_else(|| at.checked_sub_signed(TimeDelta::hours(1)))
            .ok_or_else(|| ServiceError::invalid_argument("Invalid cutoff."))?;
        if at <= since || at - since > TimeDelta::hours(24) {
            return Err(ServiceError::invalid_argument(
                "Point comparison requires a positive interval up to 24 hours.",
            ));
        }
        Ok(Self {
            lat,
            lon,
            since,
            at,
        })
    }
}

/// Compare active warning coverage at two instants, not interim crossings or safety.
#[derive(Serialize, ToSchema)]
pub struct PointContext {
    /// First observation.
    pub since: DateTime<Utc>,
    /// Second observation.
    pub at: DateTime<Utc>,
    /// Newly covered.
    pub entered: Vec<IncidentKey>,
    /// Covered at both instants.
    pub remaining: Vec<IncidentKey>,
    /// No longer covered by this warning.
    pub left: Vec<IncidentKey>,
    /// Incomplete geometry prevented comparison.
    pub unknown: Vec<IncidentKey>,
    /// Some warning keys were omitted.
    pub truncated: bool,
}

/// Select the operational history or bulletin family to map.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SituationLayer {
    /// Active warning segments.
    Warnings,
    /// Active watch segments.
    Watches,
    /// Local storm reports.
    Lsr,
    /// Mesoscale discussions.
    Mcd,
    /// Excessive rainfall outlooks.
    Ero,
    /// Storm Prediction Center outlooks.
    SpcOutlook,
}

/// Geographic bounds in west, south, east, north order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SituationBounds([f64; 4]);

impl SituationBounds {
    /// Reject partial, inverted, nonfinite and zero-area rectangles.
    pub fn parse(
        west: Option<f64>,
        south: Option<f64>,
        east: Option<f64>,
        north: Option<f64>,
    ) -> ServiceResult<Option<Self>> {
        validate_archive_spatial_inputs(None, None, None, south, north, west, east)?;
        match (west, south, east, north) {
            (None, None, None, None) => Ok(None),
            (Some(w), Some(s), Some(e), Some(n)) if w < e && s < n => Ok(Some(Self([w, s, e, n]))),
            _ => Err(ServiceError::invalid_argument(
                "Specify a complete bounding box with positive width and height.",
            )),
        }
    }

    /// Return the ordered coordinates for a PostGIS envelope.
    pub fn coordinates(self) -> [f64; 4] {
        self.0
    }
}

/// Select a single as-of instant or an exclusive-start, inclusive-end interval.
#[derive(Debug, Clone, Copy)]
pub struct SituationLayerQuery {
    /// Restrict the report layer to one published label.
    pub lsr_label: Option<super::LsrLabel>,
    /// Map source.
    pub layer: SituationLayer,
    /// Exclusive start for bulletin layers only.
    pub start: Option<DateTime<Utc>>,
    /// Optional forecast instant, independent of when the forecast was known.
    pub valid_at: Option<DateTime<Utc>>,
    /// Inclusive cutoff for every layer.
    pub end: DateTime<Utc>,
    /// Optional intersection filter.
    pub bounds: Option<SituationBounds>,
    /// Maximum number of returned features.
    pub limit: i32,
}

impl SituationLayerQuery {
    /// Reject a report-only selector on an unrelated layer.
    pub fn with_lsr_label(mut self, label: Option<super::LsrLabel>) -> ServiceResult<Self> {
        if label.is_some() && self.layer != SituationLayer::Lsr {
            return Err(ServiceError::invalid_argument(
                "Use lsr_label only for storm reports.",
            ));
        }
        self.lsr_label = label;
        Ok(self)
    }
    /// Select forecasts valid at one instant, including forecasts for future days.
    pub fn with_valid_at(mut self, instant: Option<DateTime<Utc>>) -> ServiceResult<Self> {
        if instant.is_some()
            && !matches!(
                self.layer,
                SituationLayer::Mcd | SituationLayer::Ero | SituationLayer::SpcOutlook
            )
        {
            return Err(ServiceError::invalid_argument(
                "Use valid_at only for discussions and outlooks.",
            ));
        }
        self.valid_at = instant;
        Ok(self)
    }
    /// Resolve all defaults against the same request time.
    pub fn new(
        layer: SituationLayer,
        now: DateTime<Utc>,
        active_at: Option<DateTime<Utc>>,
        start: Option<DateTime<Utc>>,
        end: Option<DateTime<Utc>>,
        bounds: Option<SituationBounds>,
        limit: Option<i32>,
    ) -> ServiceResult<Self> {
        // Validate selectors before using the appropriate time defaults.
        let (start, end) = match layer {
            SituationLayer::Warnings | SituationLayer::Watches
                if start.is_none() && end.is_none() =>
            {
                (None, active_at.unwrap_or(now))
            }
            SituationLayer::Warnings | SituationLayer::Watches => {
                return Err(ServiceError::invalid_argument(
                    "Use active_at for warnings and watches.",
                ));
            }
            _ if active_at.is_some() => {
                return Err(ServiceError::invalid_argument(
                    "Use start and end for bulletin layers.",
                ));
            }
            _ => {
                // Use a full day for outlooks and six hours for reports and discussions.
                let minutes = if matches!(layer, SituationLayer::Ero | SituationLayer::SpcOutlook) {
                    1440
                } else {
                    360
                };
                // Anchor the default window to a caller-supplied cutoff when present.
                let end = end.unwrap_or(now);
                // Avoid computing a default outside the timestamp domain.
                let start = match start {
                    Some(t) => t,
                    None => window_start(end, minutes)?,
                };
                if start >= end {
                    return Err(ServiceError::invalid_argument("start must precede end."));
                }
                (Some(start), end)
            }
        };
        Ok(Self {
            layer,
            lsr_label: None,
            valid_at: None,
            start,
            end,
            bounds,
            limit: bounded(limit.unwrap_or(1000), 1, 2000, "limit")?,
        })
    }
}

/// Validate numeric selectors without silently changing the requested result.
fn bounded(value: i32, min: i32, max: i32, name: &str) -> ServiceResult<i32> {
    if !(min..=max).contains(&value) {
        return Err(ServiceError::invalid_argument(format!(
            "{name} must be between {min} and {max}."
        )));
    }
    Ok(value)
}

/// Reject nonpositive and unrepresentable windows before timestamp subtraction.
fn window_start(end: DateTime<Utc>, minutes: i64) -> ServiceResult<DateTime<Utc>> {
    TimeDelta::try_minutes(minutes)
        .filter(|d| d > &TimeDelta::zero())
        .and_then(|d| end.checked_sub_signed(d))
        .ok_or_else(|| {
            ServiceError::invalid_argument(
                "Specify a positive window within the supported date range.",
            )
        })
}

/// Select the cells to rank by operational activity.
#[derive(Debug, Clone, Copy)]
pub struct SituationHotspotsQuery {
    /// Clip every input feature to this extent.
    pub bounds: SituationBounds,
    /// Geohash length.
    pub precision: i32,
    /// Exclusive activity boundary.
    pub start: DateTime<Utc>,
    /// Inclusive cutoff for current and recent events.
    pub end: DateTime<Utc>,
    /// Maximum number of ranked cells.
    pub limit: i32,
}

impl SituationHotspotsQuery {
    /// Require a viewport and resolve the rolling interval.
    pub fn new(
        bounds: Option<SituationBounds>,
        precision: Option<i32>,
        end: DateTime<Utc>,
        window_minutes: Option<i64>,
        limit: Option<i32>,
    ) -> ServiceResult<Self> {
        Ok(Self {
            bounds: bounds.ok_or_else(|| {
                ServiceError::invalid_argument("Hotspots require a bounding box.")
            })?,
            precision: bounded(precision.unwrap_or(4), 2, 6, "precision")?,
            start: window_start(end, window_minutes.unwrap_or(60))?,
            end,
            limit: bounded(limit.unwrap_or(50), 1, 200, "limit")?,
        })
    }
}

/// Select a regional summary with ranked offices and states.
#[derive(Debug, Clone)]
pub struct SituationSummaryQuery {
    /// Optional spatial intersection.
    pub bounds: Option<SituationBounds>,
    /// Issuing office code.
    pub office: Option<String>,
    /// UGC state abbreviation.
    pub state: Option<String>,
    /// Exclusive activity boundary.
    pub start: DateTime<Utc>,
    /// Inclusive snapshot time.
    pub end: DateTime<Utc>,
    /// Maximum entries in each ranked list.
    pub top_n: i32,
}

impl SituationSummaryQuery {
    /// Normalize regional selectors and validate the requested interval.
    pub fn new(
        bounds: Option<SituationBounds>,
        office: Option<String>,
        state: Option<String>,
        end: DateTime<Utc>,
        window_minutes: Option<i64>,
        top_n: Option<i32>,
    ) -> ServiceResult<Self> {
        // Match the uppercase codes persisted on products and VTEC rows.
        let normalize = |code: String| code.trim().to_ascii_uppercase();
        Ok(Self {
            bounds,
            office: office.map(normalize),
            state: state.map(normalize),
            start: window_start(end, window_minutes.unwrap_or(60))?,
            end,
            top_n: bounded(top_n.unwrap_or(5), 1, 10, "top_n")?,
        })
    }
}

/// A source feature or one incident's combined matching segments.
#[derive(Debug)]
pub struct SituationFeature {
    /// Distinguish reports, polygons and year-qualified incident features.
    pub id: String,
    /// Persisted geometry as GeoJSON.
    pub geometry: Value,
    /// Parent bulletin identifier.
    pub product_id: i64,
    /// Parsed bulletin title.
    pub title: Option<String>,
    /// VTEC or product office code.
    pub office: Option<String>,
    /// Parser family label.
    pub family: Option<String>,
    /// Product issuance in Unix seconds.
    pub source_timestamp_utc: i64,
    /// Parser issue total.
    pub issue_count: i32,
    /// VTEC row total.
    pub vtec_count: i32,
    /// Layer-specific facts, including geometry provenance and validity.
    pub weather: Value,
    /// Only warnings and watches have an incident key.
    pub incident: Option<IncidentKey>,
}

/// Counts per intersecting geohash cell.
#[derive(Debug, Serialize)]
pub struct SituationHotspot {
    /// Geohash identifier.
    pub cell: String,
    /// Full cell polygon.
    #[serde(skip)]
    pub geometry: Value,
    /// Distinct active keys at the cutoff.
    pub active_incident_count: i64,
    /// Distinct keys with a follow-up bulletin.
    pub updated_incident_count: i64,
    /// Operational warning bulletins.
    pub warning_product_count: i64,
    /// Individual local storm reports in this cell.
    pub lsr_count: i64,
    /// Products meeting the hail or wind threshold.
    pub severe_threshold_count: i64,
}

/// Operational snapshot and window activity in a single archive read.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SituationSummary {
    /// Exclusive activity boundary.
    pub start: DateTime<Utc>,
    /// Inclusive snapshot time.
    pub end: DateTime<Utc>,
    /// Distinct active keys at the cutoff.
    pub active_incident_count: i64,
    /// Keys first issued in the window.
    pub new_incident_count: i64,
    /// Keys with a subsequent product in the window.
    pub updated_incident_count: i64,
    /// Active keys with watch significance.
    pub active_watch_count: i64,
    /// Individual local storm reports in the selected region.
    pub lsr_count: i64,
    /// Distinct products above either inclusive threshold.
    pub severe_threshold_count: i64,
    /// Active keys grouped by phenomena code.
    pub active_incidents_by_phenomena: Vec<FacetAggregateBucket>,
    /// Offices ranked by distinct keys with activity.
    pub top_offices: Vec<FacetAggregateBucket>,
    /// States ranked by distinct keys with activity.
    pub top_states: Vec<FacetAggregateBucket>,
}

// Default windows must use the request cutoff, not the wall clock. Valid defaults alone
// do not expose mixed selectors, impossible extents or overflowing client intervals.
#[cfg(test)]
mod tests {
    use super::{
        SituationBounds, SituationHotspotsQuery, SituationLayer, SituationLayerQuery,
        SituationSummaryQuery,
    };
    use chrono::{DateTime, Utc};

    #[test]
    fn situation_selectors_and_bounds_are_strict() {
        let now = DateTime::<Utc>::UNIX_EPOCH;
        let layer = |l, a, s, e, n| SituationLayerQuery::new(l, now, a, s, e, None, n);
        assert_eq!(
            layer(SituationLayer::Warnings, None, None, None, None)
                .unwrap()
                .limit,
            1000
        );
        for (l, hours) in [
            (SituationLayer::Lsr, 6),
            (SituationLayer::Mcd, 6),
            (SituationLayer::Ero, 24),
            (SituationLayer::SpcOutlook, 24),
        ] {
            let q = layer(l, None, None, None, Some(2000)).unwrap();
            assert_eq!((now - q.start.unwrap()).num_hours(), hours);
            assert!(layer(l, Some(now), None, None, None).is_err());
        }
        assert!(layer(SituationLayer::Watches, None, None, Some(now), None).is_err());
        assert!(layer(SituationLayer::Lsr, None, Some(now), Some(now), None).is_err());
        assert!(layer(SituationLayer::Lsr, None, None, None, Some(2001)).is_err());
        let bounds =
            SituationBounds::parse(Some(-180.), Some(-90.), Some(180.), Some(90.)).unwrap();
        for x in [None, Some(f64::NAN), Some(180.), Some(-181.)] {
            assert!(SituationBounds::parse(x, Some(-90.), Some(180.), Some(90.)).is_err());
        }
        assert!(SituationHotspotsQuery::new(None, None, now, None, None).is_err());
        for m in [0, -1, i64::MAX] {
            assert!(SituationHotspotsQuery::new(bounds, None, now, Some(m), None).is_err());
        }
        let q = SituationHotspotsQuery::new(bounds, None, now, None, None).unwrap();
        assert_eq!(
            (q.precision, q.limit, (q.end - q.start).num_minutes()),
            (4, 50, 60)
        );
        let q =
            SituationSummaryQuery::new(None, Some(" koax ".into()), None, now, None, None).unwrap();
        assert_eq!((q.office.as_deref(), q.top_n), (Some("KOAX"), 5));
    }
}
