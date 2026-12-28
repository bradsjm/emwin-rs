//! Owned, versioned facts for live filters and delayed rule evaluation.
//! Each segment or storm report remains an independent matching scope.

use super::shared::{
    bbb_kind_name, hvtec_cause_name, hvtec_record_name, hvtec_severity_name, product_source_name,
    wind_hail_kind_name,
};
use crate::CompletedFileMetadata;
use emwin_parser::{
    LatLonPolygon, ProductArtifact, ProductBody, ProductEnrichment, TimeMotLocEntry, UgcSection,
    WindHailEntry,
};
use serde::{Deserialize, Serialize};

/// Freeze only fields used by filters; parser catalogs use borrowed static data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterFactsV1 {
    /// Original name before storage path selection.
    pub(super) filename: String,
    /// Payload length in bytes.
    pub(super) size: usize,
    /// Product identification route.
    pub(super) source: String,
    /// Product identifier.
    pub(super) pil: Option<String>,
    /// Catalog family.
    pub(super) family: Option<String>,
    /// Container type.
    pub(super) container: String,
    /// WMO prefix from the catalog.
    pub(super) wmo_prefix: Option<String>,
    /// Issuer code.
    pub(super) office: Option<String>,
    /// Issuer city.
    pub(super) office_city: Option<String>,
    /// Issuer state.
    pub(super) office_state: Option<String>,
    /// Bulletin amendment classification.
    pub(super) bbb_kind: Option<String>,
    /// Header origin.
    pub(super) cccc: Option<String>,
    /// Header data designator.
    pub(super) ttaaii: Option<String>,
    /// Text identifier, absent on plain WMO bulletins.
    pub(super) afos: Option<String>,
    /// Optional header suffix.
    pub(super) bbb: Option<String>,
    /// Paired diagnostic kinds and codes.
    pub(super) issues: Vec<(String, String)>,
    /// One unsegmented scope when no segment or report exists.
    pub(super) scopes: Vec<Scope>,
}

/// Keep the action and status on the same VTEC record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Event {
    /// Effective transmission class after CAP precedence.
    pub transmission: String,
    /// Hazard type.
    pub phenomena: String,
    /// Hazard significance.
    pub significance: String,
    /// Lifecycle transition.
    pub action: String,
    /// Issuing office.
    pub office: String,
    /// Tracking number.
    pub etn: u32,
}

/// Group hydrology predicates by originating gauge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Gauge {
    /// Location identifier.
    pub nwslid: String,
    /// Flood severity.
    pub severity: String,
    /// Flood cause.
    pub cause: String,
    /// Record status.
    pub record: String,
}

/// Facts that may satisfy predicates together.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct Scope {
    /// Envelope status for products with no VTEC.
    pub transmission: String,
    /// Segment action records.
    pub events: Vec<Event>,
    /// Hydrologic records.
    pub gauges: Vec<Gauge>,
    /// UGC kind and full geographic code.
    pub areas: Vec<(String, String)>,
    /// State for an individual report without UGC.
    pub report_state: Option<String>,
    /// Measurement kind and guaranteed lower bound in mph or inches.
    pub measurements: Vec<(String, Option<f64>)>,
    /// Individual observations and geographic reference points.
    pub points: Vec<(f64, f64)>,
    /// Storm motion paths in source order.
    pub paths: Vec<Vec<(f64, f64)>>,
    /// Product outlines in latitude, longitude order.
    pub polygons: Vec<Vec<(f64, f64)>>,
}

/// Non-operational envelopes override embedded operational codes, never the reverse.
pub fn transmission_class(product: &ProductEnrichment, status: Option<char>) -> &'static str {
    // CAP also identifies messages without any embedded VTEC.
    let envelope = match product.body.as_ref() {
        Some(ProductBody::VtecEvent(body)) => body.cap.as_ref(),
        Some(ProductBody::Generic(body)) => body.cap.as_ref(),
        None => None,
    };
    if let Some(cap) = envelope {
        match cap
            .status
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "test" => return "test",
            "exercise" => return "exercise",
            "system" => return "system",
            "draft" => return "draft",
            "actual" => {}
            _ => return "unknown",
        }
    }
    // Communications tests need not carry CAP or a VTEC event.
    if product.family == Some("wmo_test_message")
        || (product.header.is_some() && product.pil.as_deref() == Some("TST"))
    {
        return "test";
    }
    match product.parsed.as_ref() {
        Some(ProductArtifact::Saw(s)) if s.is_test => return "test",
        Some(ProductArtifact::Sel(s)) if s.is_test => return "test",
        _ => {}
    }
    match status {
        Some('O') => "operational",
        Some('T') => "test",
        Some('E' | 'X') => "experimental",
        None if envelope.is_some() => "operational",
        _ => "unknown",
    }
}

impl Scope {
    /// Copy the shared fields from either a generic bulletin or one VTEC segment.
    fn collect(
        &mut self,
        sections: &[UgcSection],
        polygons: &[LatLonPolygon],
        paths: &[TimeMotLocEntry],
        measurements: &[WindHailEntry],
    ) {
        for section in sections {
            for (kind, prefix, bucket) in [
                ("dispatch", 'C', &section.dispatch_areas),
                ("county", 'C', &section.counties),
                ("zone", 'Z', &section.zones),
                ("fire_zone", 'F', &section.fire_zones),
                ("marine_zone", 'Z', &section.marine_zones),
            ] {
                for (state, areas) in bucket {
                    for area in areas {
                        self.areas
                            .push((kind.into(), format!("{state}{prefix}{:03}", area.id)));
                        self.points.extend(area.lat.zip(area.lon));
                    }
                }
            }
        }
        self.polygons
            .extend(polygons.iter().map(|p| p.points.clone()));
        self.paths.extend(paths.iter().map(|p| p.points.clone()));
        self.measurements.extend(measurements.iter().map(|e| {
            (
                wind_hail_kind_name(e.kind).into(),
                e.guaranteed_lower_bound(),
            )
        }));
    }
}

/// Project one record per independently filterable scope, not a product-wide cross product.
fn project_scopes(product: &ProductEnrichment) -> Vec<Scope> {
    // Only products without a VTEC code use the envelope alone.
    let base = Scope {
        transmission: transmission_class(product, None).into(),
        ..Default::default()
    };
    if let Some(ProductBody::VtecEvent(body)) = &product.body
        && !body.segments.is_empty()
    {
        return body
            .segments
            .iter()
            .map(|s| {
                // A subsequent segment must never contribute to this segment's match.
                let mut scope = base.clone();
                scope.collect(&s.ugc_sections, &s.polygons, &s.time_mot_loc, &s.wind_hail);
                for v in &s.vtec {
                    scope.events.push(Event {
                        transmission: transmission_class(product, Some(v.status)).into(),
                        phenomena: v.phenomena.clone(),
                        significance: v.significance.to_string(),
                        action: v.action.clone(),
                        office: v.office.clone(),
                        etn: v.etn,
                    });
                }
                for h in &s.hvtec {
                    scope.gauges.push(Gauge {
                        nwslid: h.nwslid.clone(),
                        severity: hvtec_severity_name(h.severity).into(),
                        cause: hvtec_cause_name(h.cause).into(),
                        record: hvtec_record_name(h.record).into(),
                    });
                    if let Some(location) = &h.location {
                        scope.points.push((location.latitude, location.longitude));
                    }
                }
                scope
            })
            .collect();
    }
    // A state and a location must describe the same observation.
    if let Some(ProductArtifact::Lsr(lsr)) = &product.parsed
        && !lsr.reports.is_empty()
    {
        return lsr
            .reports
            .iter()
            .map(|r| Scope {
                report_state: r.state.clone(),
                points: vec![(r.latitude, r.longitude)],
                ..base.clone()
            })
            .collect();
    }
    // Merge unsegmented geometry once, even when there is no generic body.
    let mut scope = base;
    if let Some(ProductBody::Generic(b)) = &product.body {
        scope.collect(
            b.ugc.as_deref().unwrap_or_default(),
            b.latlon.as_deref().unwrap_or_default(),
            b.time_mot_loc.as_deref().unwrap_or_default(),
            b.wind_hail.as_deref().unwrap_or_default(),
        );
    }
    match product.parsed.as_ref() {
        Some(ProductArtifact::Sigmet(s)) => scope.polygons.extend(
            s.sections
                .iter()
                .filter_map(|section| section.geometry.as_ref())
                .map(|polygon| polygon.points.clone()),
        ),
        Some(ProductArtifact::Mcd(m)) => scope
            .polygons
            .extend(m.polygon.iter().map(|p| p.points.clone())),
        Some(ProductArtifact::Ero(e)) => scope.polygons.extend(
            e.outlooks
                .iter()
                .flat_map(|a| a.polygons.iter().map(|p| p.points.clone())),
        ),
        Some(ProductArtifact::SpcOutlook(s)) => scope.polygons.extend(
            s.days
                .iter()
                .flat_map(|d| &d.outlooks)
                .flat_map(|a| a.polygons.iter().map(|p| p.points.clone())),
        ),
        _ => {}
    }
    vec![scope]
}

impl From<&CompletedFileMetadata> for FilterFactsV1 {
    /// Capture a filterable version without storing references to the mutable archive.
    fn from(metadata: &CompletedFileMetadata) -> Self {
        // Use the same AFOS-before-WMO precedence as the archive.
        let p = &metadata.product;
        // Only AFOS text headers have a PIL extension.
        let text = p.header.as_ref();
        // Other WMO bulletins still supply a designator and issuer.
        let wmo = p.wmo_header.as_ref();
        Self {
            filename: metadata.filename.clone(),
            size: metadata.size,
            source: product_source_name(p.source).into(),
            pil: p.pil.clone(),
            family: p.family.map(str::to_owned),
            container: p.container.into(),
            wmo_prefix: p.wmo_prefix.map(str::to_owned),
            office: p.office.as_ref().map(|o| o.code.into()),
            office_city: p.office.as_ref().map(|o| o.city.into()),
            office_state: p.office.as_ref().map(|o| o.state.into()),
            bbb_kind: p.bbb_kind.map(|b| bbb_kind_name(b).into()),
            cccc: text
                .map(|h| h.cccc.clone())
                .or_else(|| wmo.map(|h| h.cccc.clone())),
            ttaaii: text
                .map(|h| h.ttaaii.clone())
                .or_else(|| wmo.map(|h| h.ttaaii.clone())),
            afos: text.map(|h| h.afos.clone()),
            bbb: text
                .and_then(|h| h.bbb.clone())
                .or_else(|| wmo.and_then(|h| h.bbb.clone())),
            issues: p
                .issues
                .iter()
                .map(|i| (i.kind.into(), i.code.into()))
                .collect(),
            scopes: project_scopes(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::transmission_class;
    use emwin_parser::{ExtractionOutcome, enrich_product};

    #[test]
    fn communications_tests_require_a_test_product_or_explicit_wmo_marker() {
        for raw in [
            "NTXX98 KPDT 271913\nTHIS IS A TEST MESSAGE FROM PDT",
            "NTXX98 PHEB 272000\nPTWC COOP-SIDE TEST FROM PALMER",
            "NTXX98 PHEB 280000\nPTWC PRIMARY-SIDE TEST FROM IRC",
            "NTXX98 PHEB 280100\nPTWC REDUNDANT-SIDE TEST FROM IRC",
            "WOUS99 KNCF 271914\n@pil\nTHIS IS A COMMUNICATIONS TEST MESSAGE ORIGINATING FROM THE ANCF\nSYSTEM IN SILVER SPRING.",
            "NTXX98 PAAQ 271913\nTSTMSG\nTHIS IS A TEST MESSAGE FROM AQS",
        ] {
            let product = enrich_product("WIRE.TXT", raw.as_bytes());
            assert_eq!(transmission_class(&product, None), "test", "{raw}");
            assert_eq!(
                product.extraction_quality().outcome,
                ExtractionOutcome::Unstructured
            );
            assert!(product.issues.is_empty());
            if product.header.is_none() {
                assert!(product.pil.is_none());
                assert_eq!(product.wmo_header.as_ref().unwrap().ddhhmm, &raw[12..18]);
            }
        }
        for raw in [
            "NTXX98 KPDT 271913\nADMINISTRATIVE UPDATE\nTHIS IS A TEST MESSAGE FROM PDT",
            "NTXX98 KPDT 271913\nTHIS IS A TEST MESSAGE FROM ",
            "NTXX98 KPDT 272000\nPTWC COOP-SIDE TEST FROM PALMER",
            "NTXX98 PHEB 272000\nPTWC OPERATIONAL MESSAGE",
            "NTXX98 PHEB 280100\nOPERATIONAL MESSAGE\nPTWC PRIMARY-SIDE TEST FROM IRC",
            "NTXX98 KPDT 280100\nPTWC REDUNDANT-SIDE TEST FROM IRC",
            "WOUS99 KNCF 271914\n@pil\nSYSTEM UPDATE",
            "WOUS99 KXXX 271914\n@pil\nTHIS IS A COMMUNICATIONS TEST MESSAGE ORIGINATING FROM THE ANCF",
        ] {
            let product = enrich_product("WIRE.TXT", raw.as_bytes());
            assert_eq!(transmission_class(&product, None), "unknown", "{raw}");
            assert_eq!(
                product.extraction_quality().outcome,
                ExtractionOutcome::Unsupported
            );
        }
    }
}
