//! Derived extraction quality and bounded per-family metrics.
//!
//! Source-aware checks supplement typed quality when input is available at ingestion.
//! Metrics keys are restricted to static parser
//! family names; identifier values never become metric keys.

use crate::data::{
    TextProductBodyBehavior, resolved_text_product_policy, text_product_catalog_entry,
};
use crate::{
    ProductArtifact, ProductBody, ProductEnrichment, ProductEnrichmentSource, SawAction, UgcArea,
    UgcSection, VtecEventBody, VtecEventSegment,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Derived extraction outcome for one enriched product.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionOutcome {
    /// Structured extraction succeeded without quality gaps.
    Parsed,
    /// Structured extraction produced output with parse issues or missing enrichment data.
    Partial,
    /// Recognized text product had no structured extraction expected or recovered.
    Unstructured,
    /// Recognized product family is intentionally not supported by a typed parser.
    Unsupported,
    /// Recognized supported family was parsed or classified with a failure.
    Malformed,
    /// Product could not be recognized from its headers or filename.
    Unknown,
}

impl ExtractionOutcome {
    /// All extraction outcomes in stable counter order.
    pub const ALL: [Self; 6] = [
        Self::Parsed,
        Self::Partial,
        Self::Unstructured,
        Self::Unsupported,
        Self::Malformed,
        Self::Unknown,
    ];

    /// Stable lowercase outcome name used by metrics and serialized output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Parsed => "parsed",
            Self::Partial => "partial",
            Self::Unstructured => "unstructured",
            Self::Unsupported => "unsupported",
            Self::Malformed => "malformed",
            Self::Unknown => "unknown",
        }
    }
}

/// Per-product extraction quality derived from typed enrichment output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractionQuality {
    /// Derived extraction outcome.
    pub outcome: ExtractionOutcome,
    /// Individual parser diagnostics for this product.
    pub issues: usize,
    /// Diagnostic issues caused by contradictory dates or times in the source.
    pub source_contradictions: usize,
    /// Diagnostic issues other than source contradictions.
    pub parse_issues: usize,
    /// Static parser family name, or `unknown` when classification found no family.
    pub family: &'static str,
    /// Whether structured extraction is expected for this family or catalog policy.
    pub expected_extraction: bool,
    /// Number of required geometry outputs expected from the product.
    pub required_geometry: usize,
    /// Number of required geometry outputs that are absent.
    pub missing_required_geometry: usize,
    /// Number of parsed UGC identifiers in the typed body.
    pub ugc_identifiers: usize,
    /// Unnamed marine identifiers explained by a regional synopsis heading.
    #[serde(skip_serializing_if = "is_zero")]
    pub synopsis_ugc_identifiers: usize,
    /// Unresolved UGC identifiers excluding explicit marine synopses.
    pub unknown_ugc_identifiers: usize,
    /// Number of station identifiers left unresolved by typed parsers.
    pub unresolved_stations: usize,
    /// Explicit, timed METAR/SPECI headers in the source.
    pub metar_source_reports: usize,
    /// Source headers matched to decoded kind, station and observation time.
    pub metar_matched_reports: usize,
    /// Source headers with no corresponding decoded report.
    pub metar_missing_reports: usize,
}

/// Keep unaffected per-product replay records unchanged.
fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// Bounded cumulative extraction counters for one outcome scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FamilyExtractionMetrics {
    /// Products with clean structured extraction.
    pub parsed: u64,
    /// Products that produced at least one parser diagnostic.
    #[serde(default)]
    pub products_with_issues_total: u64,
    /// Individual parser diagnostics across all outcomes.
    #[serde(default)]
    pub issues_total: u64,
    /// Diagnostic issues caused by contradictory dates or times in the source.
    #[serde(default)]
    pub source_contradictions_total: u64,
    /// Diagnostic issues other than source contradictions.
    #[serde(default)]
    pub parse_issues_total: u64,
    /// Products with structured output plus parse or enrichment gaps.
    pub partial: u64,
    /// Recognized text products without structured extraction.
    pub unstructured: u64,
    /// Recognized families intentionally without typed extraction support.
    pub unsupported: u64,
    /// Supported families that failed extraction.
    pub malformed: u64,
    /// Products that could not be classified.
    pub unknown: u64,
    /// Products counted in the expected extraction denominator.
    pub expected_extraction_total: u64,
    /// Required geometry outputs expected across processed products.
    pub required_geometry_total: u64,
    /// Required geometry outputs that were not produced.
    pub missing_required_geometry_total: u64,
    /// Parsed UGC identifiers across processed products.
    pub ugc_identifiers_total: u64,
    /// Explicit marine synopsis identifiers included in the UGC total.
    #[serde(default)]
    pub synopsis_ugc_identifiers_total: u64,
    /// Unresolved identifiers excluding explicit marine synopses.
    pub unknown_ugc_identifiers_total: u64,
    /// Station identifiers left unresolved by typed parsers.
    pub unresolved_stations_total: u64,
    /// Explicit, timed METAR/SPECI headers in the source.
    #[serde(default)]
    pub metar_source_reports_total: u64,
    /// Source headers matched to decoded kind, station and observation time.
    #[serde(default)]
    pub metar_matched_reports_total: u64,
    /// Source headers with no corresponding decoded report.
    #[serde(default)]
    pub metar_missing_reports_total: u64,
}

impl FamilyExtractionMetrics {
    /// Adds one derived product quality outcome to these counters.
    fn record(&mut self, quality: &ExtractionQuality) {
        match quality.outcome {
            ExtractionOutcome::Parsed => self.parsed += 1,
            ExtractionOutcome::Partial => self.partial += 1,
            ExtractionOutcome::Unstructured => self.unstructured += 1,
            ExtractionOutcome::Unsupported => self.unsupported += 1,
            ExtractionOutcome::Malformed => self.malformed += 1,
            ExtractionOutcome::Unknown => self.unknown += 1,
        }
        self.metar_source_reports_total += count_to_u64(quality.metar_source_reports);
        self.metar_matched_reports_total += count_to_u64(quality.metar_matched_reports);
        self.metar_missing_reports_total += count_to_u64(quality.metar_missing_reports);
        self.issues_total += count_to_u64(quality.issues);
        self.source_contradictions_total += count_to_u64(quality.source_contradictions);
        self.parse_issues_total += count_to_u64(quality.parse_issues);
        self.products_with_issues_total += u64::from(quality.issues > 0);
        if quality.expected_extraction {
            self.expected_extraction_total += 1;
        }
        self.required_geometry_total += count_to_u64(quality.required_geometry);
        self.missing_required_geometry_total += count_to_u64(quality.missing_required_geometry);
        self.ugc_identifiers_total += count_to_u64(quality.ugc_identifiers);
        self.synopsis_ugc_identifiers_total += count_to_u64(quality.synopsis_ugc_identifiers);
        self.unknown_ugc_identifiers_total += count_to_u64(quality.unknown_ugc_identifiers);
        self.unresolved_stations_total += count_to_u64(quality.unresolved_stations);
    }
}

/// Cumulative extraction metrics grouped by static parser family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExtractionMetrics {
    /// Aggregate counters across all processed products.
    pub totals: FamilyExtractionMetrics,
    /// Bounded per-family counters keyed only by static parser family names.
    pub families: BTreeMap<String, FamilyExtractionMetrics>,
}

impl ExtractionMetrics {
    /// Records one product quality outcome in aggregate and family counters.
    pub fn record(&mut self, quality: &ExtractionQuality) {
        self.totals.record(quality);
        self.families
            .entry(quality.family.to_string())
            .or_default()
            .record(quality);
    }
}

impl ProductEnrichment {
    /// Check explicit no-data and narrative formats as well as timed METAR/SPECI headers.
    /// Missing reports change the outcome from `Parsed` to `Partial`.
    pub fn extraction_quality_with_source(&self, source: &[u8]) -> ExtractionQuality {
        // Unrelated families do not require a second pass over the bytes.
        let mut quality = self.extraction_quality();
        // Do not exempt missing data on the strength of a product code alone.
        if quality.family == "nws_text_product"
            && quality.outcome == ExtractionOutcome::Unstructured
            && let Some(pil @ ("OFF" | "CGR")) = self.pil.as_deref()
            && let Ok(text) =
                crate::header::condition_text_bytes(&crate::pipeline::normalize_text_bytes(source))
            && let Ok(report) = crate::header::parse_text_product_conditioned_ref(&text)
            && self.header.as_ref() == Some(&report.header.to_owned())
            && no_marine_data_expected(pil, report.body_text)
        {
            quality.expected_extraction = false;
        }
        if quality.family != "metar_collective" {
            return quality;
        }
        // Decrement one decoded occurrence per match. Bare and unrelated rows cannot mask losses.
        let mut available = std::collections::HashMap::new();
        if let Some(ProductArtifact::Metar(bulletin)) = &self.parsed {
            for report in &bulletin.reports {
                *available
                    .entry((
                        report.kind,
                        report.station.as_str(),
                        report.observation_time.as_str(),
                    ))
                    .or_insert(0usize) += 1;
            }
        }
        // Scan the original delimiters, not normalized report strings or issue counts.
        let text = String::from_utf8_lossy(source);
        for key in text
            .split(['\n', '\r', '='])
            .filter_map(crate::specialized::metar::explicit_header)
        {
            quality.metar_source_reports += 1;
            if let Some(count) = available.get_mut(&key)
                && *count > 0
            {
                quality.metar_matched_reports += 1;
                *count -= 1;
            } else {
                quality.metar_missing_reports += 1;
            }
        }
        if quality.metar_missing_reports > 0 && quality.outcome == ExtractionOutcome::Parsed {
            quality.outcome = ExtractionOutcome::Partial;
        }
        quality
    }

    /// Derives extraction quality from typed headers, bodies, artifacts, and issues.
    pub fn extraction_quality(&self) -> ExtractionQuality {
        // Stable metric key derived only from the parser's static family labels.
        let family = self.family.unwrap_or("unknown");
        // Body output is inspected only for presence, never for raw source fields.
        let body_has_content = self.body.as_ref().is_some_and(body_has_content);
        // Contradictory source timestamps form a disjoint subset of all parser issues.
        let source_contradictions = self
            .issues
            .iter()
            .filter(|issue| is_source_contradiction(issue.code))
            .count();
        // Per-product geometry and identifier counts are accumulated from typed output only.
        let mut quality = ExtractionQuality {
            outcome: ExtractionOutcome::Unknown,
            issues: self.issues.len(),
            source_contradictions,
            parse_issues: self.issues.len() - source_contradictions,
            family,
            expected_extraction: false,
            required_geometry: 0,
            missing_required_geometry: 0,
            ugc_identifiers: 0,
            synopsis_ugc_identifiers: 0,
            unknown_ugc_identifiers: 0,
            unresolved_stations: 0,
            metar_source_reports: 0,
            metar_matched_reports: 0,
            metar_missing_reports: 0,
        };
        // Body geometry existence is needed to decide whether SAW watch geometry is missing.
        let mut body_has_polygon = false;
        if let Some(body) = &self.body {
            match body {
                ProductBody::VtecEvent(body) => {
                    body_has_polygon = body
                        .segments
                        .iter()
                        .any(|segment| !segment.polygons.is_empty());
                    count_vtec_body_quality(body, &mut quality);
                }
                ProductBody::Generic(body) => {
                    body_has_polygon = body
                        .latlon
                        .as_ref()
                        .is_some_and(|polygons| !polygons.is_empty());
                    if let Some(sections) = &body.ugc {
                        count_ugc_sections(sections, &mut quality);
                    }
                }
            }
        }
        if let Some(artifact) = &self.parsed {
            count_artifact_quality(artifact, body_has_polygon, &mut quality);
        }

        quality.expected_extraction = expected_extraction(self, family, body_has_content);
        // Typed artifact or body output makes the product extracted rather than unstructured.
        let has_output = self.parsed.is_some() || body_has_content;
        // Any parser issue or measured enrichment gap downgrades output to partial.
        let has_quality_gap = !self.issues.is_empty()
            || quality.missing_required_geometry > 0
            || quality.unknown_ugc_identifiers > 0
            || quality.unresolved_stations > 0;
        quality.outcome = if has_output {
            if has_quality_gap {
                ExtractionOutcome::Partial
            } else {
                ExtractionOutcome::Parsed
            }
        } else if is_unsupported(self) {
            ExtractionOutcome::Unsupported
        } else if self.family.is_none() && self.source == ProductEnrichmentSource::Unknown {
            ExtractionOutcome::Unknown
        } else if family == "nws_text_product" {
            if self.issues.is_empty() {
                ExtractionOutcome::Unstructured
            } else {
                ExtractionOutcome::Malformed
            }
        } else if quality.expected_extraction || !self.issues.is_empty() {
            ExtractionOutcome::Malformed
        } else {
            ExtractionOutcome::Unstructured
        };
        quality
    }
}

/// Require affirmative evidence for each code-free marine format.
fn no_marine_data_expected(pil: &str, body: &str) -> bool {
    // Ignore blank separators, but not station rows or other nonempty content.
    let mut lines = body.lines().map(str::trim).filter(|line| !line.is_empty());
    // A title alone does not establish that a forecast or table was transmitted.
    let title = lines.next().unwrap_or_default();
    match pil {
        "OFF" => {
            title
                .to_ascii_uppercase()
                .starts_with("NAVTEX MARINE FORECAST FOR ")
                && lines.any(|line| {
                    // A named period must contain forecast text, not just a synopsis heading.
                    line.strip_prefix('.')
                        .and_then(|s| s.split_once("..."))
                        .is_some_and(|(period, forecast)| {
                            !forecast.trim().is_empty()
                                && [
                                    "TODAY", "TONIGHT", "MON", "TUE", "WED", "THU", "FRI", "SAT",
                                    "SUN",
                                ]
                                .contains(&period.to_ascii_uppercase().as_str())
                        })
                })
        }
        "CGR" => {
            // Only the empty coastal table is exempt, never a mixed or damaged table.
            title.eq_ignore_ascii_case("COASTAL WEATHER OBSERVATIONS")
                && lines
                    .next()
                    .is_some_and(|line| line.starts_with("NATIONAL WEATHER SERVICE "))
                && lines
                    .next()
                    .is_some_and(|line| line.starts_with(|c: char| c.is_ascii_digit()))
                && lines.next().is_some_and(|line| {
                    line.split_ascii_whitespace().eq([
                        "ID", "WX", "VSB", "WIND", "WAVE", "SEA", "AIR", "REMARKS", "STATION",
                        "NAME",
                    ])
                })
                && lines.next() == Some("NO REPORTS")
                && matches!(lines.next(), None | Some("$$"))
                && lines.next().is_none()
        }
        _ => false,
    }
}

/// Converts a usize count into a metric counter without truncation.
fn count_to_u64(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// Returns whether an issue code marks a contradiction in the source data.
fn is_source_contradiction(code: &str) -> bool {
    matches!(
        code,
        "aag_temporal_conflict" | "shef_creation_date_mismatch"
    )
}

/// Returns whether typed body output contains any extracted field.
fn body_has_content(body: &ProductBody) -> bool {
    match body {
        ProductBody::VtecEvent(body) => !body.segments.is_empty(),
        ProductBody::Generic(body) => body != &crate::GenericBody::default(),
    }
}

/// Returns whether extraction is expected for this product family or catalog policy.
fn expected_extraction(
    enrichment: &ProductEnrichment,
    family: &'static str,
    body_has_content: bool,
) -> bool {
    if enrichment.parsed.is_some() || body_has_content {
        return true;
    }
    if family == "nws_text_product" {
        return generic_text_expects_extraction(enrichment);
    }
    if matches!(
        family,
        "unknown" | "wmo_test_message" | "empty_hydrologic_report"
    ) || is_unsupported(enrichment)
    {
        return false;
    }
    true
}

/// Determine whether a generic product without output still called for extraction.
fn generic_text_expects_extraction(enrichment: &ProductEnrichment) -> bool {
    // Use the base catalog only when the full AFOS policy is unavailable.
    let policy = enrichment
        .header
        .as_ref()
        .and_then(|header| resolved_text_product_policy(&header.afos))
        .map(|policy| (policy.pil, policy.extractors))
        .or_else(|| {
            enrichment
                .pil
                .as_deref()
                .and_then(text_product_catalog_entry)
                .filter(|entry| entry.body_behavior == TextProductBodyBehavior::Catalog)
                .map(|entry| (entry.pil, entry.extractors))
        });
    match policy {
        // Discussions and public statements may contain only prose, including zone references.
        Some(("AFD" | "PNS", [crate::BodyExtractorId::Ugc])) => !enrichment.issues.is_empty(),
        Some((_, extractors)) => !extractors.is_empty(),
        None => false,
    }
}

/// Returns whether the enrichment represents a recognized unsupported family.
fn is_unsupported(enrichment: &ProductEnrichment) -> bool {
    enrichment.source == ProductEnrichmentSource::FilenameNonText
        || enrichment.family.is_some_and(is_unsupported_family)
        || enrichment
            .issues
            .iter()
            .any(|issue| issue.code.starts_with("unsupported_"))
}

/// Returns whether a static parser family is explicitly unsupported.
fn is_unsupported_family(family: &str) -> bool {
    family == "unsupported_wmo_bulletin"
        || family.starts_with("canadian_")
        || matches!(
            family,
            "airmet_bulletin"
                | "surface_observation_bulletin"
                | "international_pirep_bulletin"
                | "international_sigmet_bulletin"
                | "multipart_taf_bulletin"
        )
}

/// Counts geometry, UGC, and station quality for a VTEC event body.
fn count_vtec_body_quality(body: &VtecEventBody, quality: &mut ExtractionQuality) {
    for segment in &body.segments {
        count_segment_geometry(segment, quality);
        count_ugc_sections(&segment.ugc_sections, quality);
        for code in &segment.hvtec {
            // NWS VTEC uses 00000 when a flood product has no forecast point.
            if code.nwslid != "00000" && code.location.is_none() {
                quality.unresolved_stations += 1;
            }
        }
    }
}

/// Counts whether a VTEC segment requires and has its polygon.
fn count_segment_geometry(segment: &VtecEventSegment, quality: &mut ExtractionQuality) {
    // County and zone watches use administrative boundaries. A river cancellation does not require a new storm polygon.
    if segment.vtec.iter().any(|code| {
        code.significance == 'W'
            && matches!(code.phenomena.as_str(), "SV" | "TO" | "FF" | "FA" | "MA")
            && matches!(code.action.as_str(), "NEW" | "CON" | "EXT" | "EXA" | "EXB")
    }) {
        quality.required_geometry += 1;
        if segment.polygons.is_empty() {
            quality.missing_required_geometry += 1;
        }
    }
}

/// Counts UGC identifiers and catalog enrichment gaps across typed sections.
fn count_ugc_sections(sections: &[UgcSection], quality: &mut ExtractionQuality) {
    for section in sections {
        count_ugc_groups(&section.counties, quality);
        count_ugc_groups(&section.dispatch_areas, quality);
        count_ugc_groups(&section.zones, quality);
        count_ugc_groups(&section.fire_zones, quality);
        if section.marine_synopsis {
            // The parsed header contains exactly one marine identifier.
            quality.ugc_identifiers += 1;
            quality.synopsis_ugc_identifiers += 1;
        } else {
            count_ugc_groups(&section.marine_zones, quality);
        }
    }
}

/// Counts UGC identifiers in one class/state map and records unknown entries.
fn count_ugc_groups(groups: &BTreeMap<String, Vec<UgcArea>>, quality: &mut ExtractionQuality) {
    for areas in groups.values() {
        for area in areas {
            quality.ugc_identifiers += 1;
            // Report unresolved identifiers uniformly, without guessing their local meaning.
            if area.name.is_none() {
                quality.unknown_ugc_identifiers += 1;
            }
        }
    }
}

/// Counts required geometry and unresolved stations from typed artifacts.
fn count_artifact_quality(
    artifact: &ProductArtifact,
    body_has_polygon: bool,
    quality: &mut ExtractionQuality,
) {
    match artifact {
        ProductArtifact::Ero(bulletin) => {
            for outlook in &bulletin.outlooks {
                quality.required_geometry += 1;
                if outlook.polygons.is_empty() {
                    quality.missing_required_geometry += 1;
                }
                quality.unresolved_stations += outlook.unresolved_stations.len();
            }
        }
        ProductArtifact::Saw(bulletin) => {
            if matches!(bulletin.action, SawAction::Issue) {
                quality.required_geometry += 1;
                if bulletin.polygon.is_none() && !body_has_polygon {
                    quality.missing_required_geometry += 1;
                }
            }
        }
        ProductArtifact::Cwa(bulletin) => {
            if !bulletin.is_cancelled {
                quality.required_geometry += 1;
                if bulletin.geometry.is_none() {
                    quality.missing_required_geometry += 1;
                }
            }
        }
        ProductArtifact::Mcd(bulletin) => {
            quality.required_geometry += 1;
            if bulletin.polygon.is_none() {
                quality.missing_required_geometry += 1;
            }
        }
        ProductArtifact::Sigmet(bulletin) => {
            for section in &bulletin.sections {
                if !section.is_cancellation && section.kind != "none" {
                    quality.required_geometry += 1;
                    if section.geometry.is_none() {
                        quality.missing_required_geometry += 1;
                    }
                }
            }
        }
        ProductArtifact::SpcOutlook(bulletin) => {
            for day in &bulletin.days {
                for area in &day.outlooks {
                    quality.required_geometry += 1;
                    if area.polygons.is_empty() {
                        quality.missing_required_geometry += 1;
                    }
                }
            }
        }
        // New artifacts derive parsed/partial outcome without needing custom geometry rules here.
        _ => {}
    }
}
