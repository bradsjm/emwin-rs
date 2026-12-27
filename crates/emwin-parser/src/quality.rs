//! Derived extraction quality and bounded per-family metrics.
//!
//! Quality is calculated from the typed enrichment result only, so callers do not need
//! to retain or re-parse raw product bytes. Metrics keys are restricted to static parser
//! family names; identifier values never become metric keys.

use crate::data::{
    TextProductBodyBehavior, resolved_text_product_policy, text_product_catalog_entry,
};
use crate::{
    GenericBody, ProductArtifact, ProductBody, ProductEnrichment, ProductEnrichmentSource,
    SawAction, UgcArea, UgcSection, VtecEventBody, VtecEventSegment,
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
    /// Number of parsed UGC identifiers without catalog enrichment.
    pub unknown_ugc_identifiers: usize,
    /// Number of station identifiers left unresolved by typed parsers.
    pub unresolved_stations: usize,
}

/// Bounded cumulative extraction counters for one outcome scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FamilyExtractionMetrics {
    /// Products with clean structured extraction.
    pub parsed: u64,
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
    /// Parsed UGC identifiers without catalog enrichment.
    pub unknown_ugc_identifiers_total: u64,
    /// Station identifiers left unresolved by typed parsers.
    pub unresolved_stations_total: u64,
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
        if quality.expected_extraction {
            self.expected_extraction_total += 1;
        }
        self.required_geometry_total += count_to_u64(quality.required_geometry);
        self.missing_required_geometry_total += count_to_u64(quality.missing_required_geometry);
        self.ugc_identifiers_total += count_to_u64(quality.ugc_identifiers);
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
    /// Derives extraction quality from typed headers, bodies, artifacts, and issues.
    pub fn extraction_quality(&self) -> ExtractionQuality {
        // Stable metric key derived only from the parser's static family labels.
        let family = self.family.unwrap_or("unknown");
        // Body output is inspected only for presence, never for raw source fields.
        let body_has_content = self.body.as_ref().is_some_and(body_has_content);
        // Per-product geometry and identifier counts are accumulated from typed output only.
        let mut quality = ExtractionQuality {
            outcome: ExtractionOutcome::Unknown,
            family,
            expected_extraction: false,
            required_geometry: 0,
            missing_required_geometry: 0,
            ugc_identifiers: 0,
            unknown_ugc_identifiers: 0,
            unresolved_stations: 0,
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
                    count_generic_body_quality(body, &mut quality);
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

/// Converts a usize count into a metric counter without truncation.
fn count_to_u64(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// Returns whether typed body output contains any extracted field.
fn body_has_content(body: &ProductBody) -> bool {
    match body {
        ProductBody::VtecEvent(body) => !body.segments.is_empty(),
        ProductBody::Generic(body) => body != &GenericBody::default(),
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
    if family == "unknown" || is_unsupported(enrichment) {
        return false;
    }
    true
}

/// Returns whether a generic text product's catalog policy expects body extraction.
fn generic_text_expects_extraction(enrichment: &ProductEnrichment) -> bool {
    if let Some(header) = &enrichment.header
        && let Some(policy) = resolved_text_product_policy(&header.afos)
    {
        return !policy.extractors.is_empty();
    }
    enrichment
        .pil
        .as_deref()
        .and_then(text_product_catalog_entry)
        .is_some_and(|entry| {
            // Catalog extraction policy requires an explicit non-empty extractor list.
            let catalog_expects = entry.body_behavior == TextProductBodyBehavior::Catalog;
            catalog_expects && !entry.extractors.is_empty()
        })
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

/// Counts geometry, UGC, and station quality for a generic body.
fn count_generic_body_quality(body: &GenericBody, quality: &mut ExtractionQuality) {
    if let Some(sections) = &body.ugc {
        count_ugc_sections(sections, quality);
    }
}

/// Counts geometry, UGC, and station quality for a VTEC event body.
fn count_vtec_body_quality(body: &VtecEventBody, quality: &mut ExtractionQuality) {
    for segment in &body.segments {
        count_segment_geometry(segment, quality);
        count_ugc_sections(&segment.ugc_sections, quality);
        for code in &segment.hvtec {
            if code.location.is_none() {
                quality.unresolved_stations += 1;
            }
        }
    }
}

/// Counts whether a VTEC segment requires and has its polygon.
fn count_segment_geometry(segment: &VtecEventSegment, quality: &mut ExtractionQuality) {
    if !segment_has_polygon_required_ugc(segment)
        || segment_has_marine_only_ugc(segment)
        || segment_is_watch_only(segment)
    {
        return;
    }
    quality.required_geometry += 1;
    if segment.polygons.is_empty() {
        quality.missing_required_geometry += 1;
    }
}

/// Returns whether a segment has county or fire-zone UGC that requires a polygon.
fn segment_has_polygon_required_ugc(segment: &VtecEventSegment) -> bool {
    segment
        .ugc_sections
        .iter()
        .any(|section| !section.counties.is_empty() || !section.fire_zones.is_empty())
}

/// Returns whether all UGC on a segment is marine-only.
fn segment_has_marine_only_ugc(segment: &VtecEventSegment) -> bool {
    !segment.ugc_sections.is_empty()
        && segment.ugc_sections.iter().all(|section| {
            section.counties.is_empty()
                && section.zones.is_empty()
                && section.fire_zones.is_empty()
                && !section.marine_zones.is_empty()
        })
}

/// Returns whether every VTEC code on a segment is a watch.
fn segment_is_watch_only(segment: &VtecEventSegment) -> bool {
    !segment.vtec.is_empty() && segment.vtec.iter().all(|code| code.significance == 'A')
}

/// Counts UGC identifiers and catalog enrichment gaps across typed sections.
fn count_ugc_sections(sections: &[UgcSection], quality: &mut ExtractionQuality) {
    for section in sections {
        count_ugc_groups(&section.counties, quality);
        count_ugc_groups(&section.zones, quality);
        count_ugc_groups(&section.fire_zones, quality);
        count_ugc_groups(&section.marine_zones, quality);
    }
}

/// Counts UGC identifiers in one class/state map and records unknown entries.
fn count_ugc_groups(groups: &BTreeMap<String, Vec<UgcArea>>, quality: &mut ExtractionQuality) {
    for areas in groups.values() {
        for area in areas {
            quality.ugc_identifiers += 1;
            if area.name.is_none() || area.lat.is_none() || area.lon.is_none() {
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
                if !section.is_cancellation {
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

#[cfg(test)]
mod tests {
    //! Extraction quality must classify each parser family outcome from typed enrichment data.
    //! The class change adds new quality metrics; existing parser tests only asserted parser
    //! output and issue presence, so they did not cover the derived outcome or bounded counters.

    use super::{ExtractionMetrics, ExtractionOutcome, FamilyExtractionMetrics};
    use crate::enrich_product;

    const CLI_FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/products/specialized/cli/CLI-CLIDSM.txt");
    const UNSOLVED_GEOMETRY_FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/products/generic/flood_warning/FLWCAE-1.txt");
    const UNKNOWN_UGC_FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/products/generic/red_flag_warning/RFWBOI_fakeugc.txt");
    const ERO_UNRESOLVED_FIXTURE: &[u8] = include_bytes!(
        "../tests/fixtures/products/specialized/ero/202107132156-KWBC-FOUS30-RBG94E.txt"
    );
    const UNSTRUCTURED_FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/products/generic/regional_weather_roundup/RWRALYNY.TXT");
    const UNSUPPORTED_FIXTURE: &[u8] = include_bytes!(
        "../tests/fixtures/products/wmo/canadian_severe_thunderstorm_warning_bulletin/SVRW11CN.txt"
    );
    const MALFORMED_FIXTURE: &[u8] =
        include_bytes!("../tests/fixtures/products/specialized/lsr/LSR-LSR_empty.txt");

    #[test]
    fn classifies_clean_parsed_fixture() {
        let enrichment = enrich_product("CLIDSM.txt", CLI_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Parsed);
        assert_eq!(quality.family, "cli_bulletin");
        assert!(quality.expected_extraction);
        assert_eq!(quality.required_geometry, 0);
        assert_eq!(quality.missing_required_geometry, 0);
        assert_eq!(quality.ugc_identifiers, 0);
        assert_eq!(quality.unknown_ugc_identifiers, 0);
        assert_eq!(quality.unresolved_stations, 0);
    }

    #[test]
    fn classifies_partial_vtec_missing_required_polygon_fixture() {
        let enrichment = enrich_product("FLWCAE-1.txt", UNSOLVED_GEOMETRY_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Partial);
        assert_eq!(quality.family, "nws_text_product");
        assert!(quality.expected_extraction);
        assert_eq!(quality.required_geometry, 1);
        assert_eq!(quality.missing_required_geometry, 1);
        assert_eq!(quality.ugc_identifiers, 2);
        assert_eq!(quality.unknown_ugc_identifiers, 0);
        assert_eq!(quality.unresolved_stations, 1);
    }

    #[test]
    fn classifies_partial_unknown_ugc_fixture() {
        let enrichment = enrich_product("RFWBOI.TXT", UNKNOWN_UGC_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Partial);
        assert_eq!(quality.family, "nws_text_product");
        assert!(quality.expected_extraction);
        assert_eq!(quality.required_geometry, 0);
        assert_eq!(quality.ugc_identifiers, 2);
        assert_eq!(quality.unknown_ugc_identifiers, 2);
    }

    #[test]
    fn classifies_ero_unresolved_station_fixture() {
        let enrichment = enrich_product("RBG94E.TXT", ERO_UNRESOLVED_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Partial);
        assert_eq!(quality.family, "ero_bulletin");
        assert!(quality.expected_extraction);
        assert_eq!(quality.required_geometry, 1);
        assert_eq!(quality.missing_required_geometry, 1);
        assert_eq!(quality.unresolved_stations, 1);
    }

    #[test]
    fn classifies_unstructured_fixture_from_catalog_policy() {
        let enrichment = enrich_product("RWRALY.TXT", UNSTRUCTURED_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Unstructured);
        assert_eq!(quality.family, "nws_text_product");
        assert!(!quality.expected_extraction);
    }

    #[test]
    fn classifies_unsupported_fixture() {
        let enrichment = enrich_product("SVRW11CN.TXT", UNSUPPORTED_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Unsupported);
        assert_eq!(
            quality.family,
            "canadian_severe_thunderstorm_warning_bulletin"
        );
        assert!(!quality.expected_extraction);
    }

    #[test]
    fn classifies_malformed_supported_family_fixture() {
        let enrichment = enrich_product("LSRMAF.TXT", MALFORMED_FIXTURE);
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Malformed);
        assert_eq!(quality.family, "lsr_bulletin");
        assert!(quality.expected_extraction);
    }

    #[test]
    fn classifies_unknown_payload() {
        let enrichment = enrich_product("UNKNOWN.BIN", b"payload");
        let quality = enrichment.extraction_quality();

        assert_eq!(quality.outcome, ExtractionOutcome::Unknown);
        assert_eq!(quality.family, "unknown");
        assert!(!quality.expected_extraction);
    }

    #[test]
    fn metrics_group_outcomes_by_bounded_family_and_totals() {
        let mut metrics = ExtractionMetrics::default();
        let mut record = |filename: &str, bytes: &[u8]| {
            let enrichment = enrich_product(filename, bytes);
            metrics.record(&enrichment.extraction_quality());
        };
        record("CLIDSM.txt", CLI_FIXTURE);
        record("FLWCAE-1.txt", UNSOLVED_GEOMETRY_FIXTURE);
        record("RFWBOI.TXT", UNKNOWN_UGC_FIXTURE);
        record("RBG94E.TXT", ERO_UNRESOLVED_FIXTURE);
        record("RWRALY.TXT", UNSTRUCTURED_FIXTURE);
        record("SVRW11CN.TXT", UNSUPPORTED_FIXTURE);
        record("LSRMAF.TXT", MALFORMED_FIXTURE);
        record("UNKNOWN.BIN", b"payload");

        let text = metrics.families["nws_text_product"].clone();
        assert_eq!(
            text,
            FamilyExtractionMetrics {
                partial: 2,
                unstructured: 1,
                expected_extraction_total: 2,
                missing_required_geometry_total: 1,
                required_geometry_total: 1,
                ugc_identifiers_total: 4,
                unknown_ugc_identifiers_total: 2,
                unresolved_stations_total: 1,
                ..FamilyExtractionMetrics::default()
            }
        );
        assert_eq!(metrics.families["cli_bulletin"].parsed, 1);
        assert_eq!(metrics.families["ero_bulletin"].partial, 1);
        assert_eq!(metrics.families["lsr_bulletin"].malformed, 1);
        assert_eq!(
            metrics
                .families
                .get("canadian_severe_thunderstorm_warning_bulletin")
                .map(|family| family.unsupported),
            Some(1)
        );
        assert_eq!(metrics.families["unknown"].unknown, 1);
        assert_eq!(metrics.totals.parsed, 1);
        assert_eq!(metrics.totals.partial, 3);
        assert_eq!(metrics.totals.unstructured, 1);
        assert_eq!(metrics.totals.unsupported, 1);
        assert_eq!(metrics.totals.malformed, 1);
        assert_eq!(metrics.totals.unknown, 1);
        assert_eq!(metrics.totals.expected_extraction_total, 5);
        assert_eq!(metrics.totals.required_geometry_total, 2);
        assert_eq!(metrics.totals.missing_required_geometry_total, 2);
        assert_eq!(metrics.totals.unresolved_stations_total, 2);
        assert_eq!(metrics.families.len(), 6);
        assert!(
            metrics
                .families
                .keys()
                .all(|family| !family.contains("RFWBOI") && !family.contains("CLIDSM"))
        );
    }
}
