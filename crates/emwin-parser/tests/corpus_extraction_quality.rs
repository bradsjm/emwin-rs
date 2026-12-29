//! Extraction quality classifies outcomes and bounded counters from typed enrichment data.
//! Source contradictions must form an exact-code partition of parser issues, and legacy
//! metric payloads must default missing partition counters to zero; existing tests covered
//! outputs and outcome counts without checking issue partitions or deserialization defaults.
//! Catalog-resolved UGC areas and NWSLID stations must not produce false unknown-area or
//! unresolved-station gaps.

mod common;
use emwin_parser::{
    ExtractionMetrics, ExtractionOutcome, FamilyExtractionMetrics, ProductParseIssue,
};

#[test]
fn attached_corrections_match_their_source_headers() {
    let raw = b"399\nNZUS99 KBOU 280108\nSYNBOU\nMETAR KFNL 280056Z RMK AO2\nMETARCOR KDEN 280100Z NIL\nSPECICOR KAAA 280102Z 00000KT\nMETARKBBB 280103Z NIL\nMETAR KCCC COR 280104Z NIL";
    let p = common::inline("SYNBOU.TXT", raw);
    let q = p.extraction_quality_with_source(raw);
    assert_eq!((q.metar_source_reports, q.metar_matched_reports), (5, 5));
    assert!(p.issues.is_empty());
    let Some(emwin_parser::ProductArtifact::Metar(b)) = p.parsed else {
        panic!("expected reports")
    };
    assert!(b.reports[1].correction && b.reports[2].correction);
    assert_eq!(b.reports[3].station, "KBBB");
    assert_eq!(b.reports[4].station, "KCCC");
    assert!(b.reports[4].correction);
}

#[test]
fn source_comparison_detects_absorbed_and_repeated_reports_even_with_equal_counts() {
    let raw=b"399\nNZUS99 KBOU 280108\nSYNBOU\n\nMETAR KFNL 280056Z RMK AO2\nMETAR KFNL 280056Z NIL\nSPECI KFNL 280056Z NIL=KABC 280100Z NIL=";
    let mut p = common::inline("SYNBOU.TXT", raw);
    let complete = p.extraction_quality_with_source(raw);
    assert_eq!(
        (
            complete.metar_source_reports,
            complete.metar_matched_reports
        ),
        (3, 3)
    );
    let Some(emwin_parser::ProductArtifact::Metar(b)) = &mut p.parsed else {
        panic!("METAR reports required")
    };
    assert_eq!(b.reports.len(), 4);
    b.reports.remove(1);
    let q = p.extraction_quality_with_source(raw);
    assert_eq!(
        (
            q.metar_source_reports,
            q.metar_matched_reports,
            q.metar_missing_reports
        ),
        (3, 2, 1)
    );
    assert_eq!(q.outcome, ExtractionOutcome::Partial);
    p.parsed = None;
    let lost = p.extraction_quality_with_source(raw);
    assert_eq!(lost.metar_missing_reports, 3);
    let mut metrics = ExtractionMetrics::default();
    metrics.record(&q);
    metrics.record(&lost);
    for counters in [&metrics.totals, &metrics.families["metar_collective"]] {
        assert_eq!(counters.metar_source_reports_total, 6);
        assert_eq!(counters.metar_matched_reports_total, 2);
        assert_eq!(counters.metar_missing_reports_total, 4);
    }
}

#[test]
fn unresolved_county_identifiers_count_even_in_tide_bulletins() {
    for (afos, areas, total, unknown) in [
        ("TIDMLB", "FLC996-997-999", 3, 3),
        ("TIDKEY", "FLC998-999", 2, 2),
        ("TIDMLB", "FLC998", 1, 1),
        ("TIDKEY", "GAC999", 1, 1),
        ("TIDKEY", "FLZ999", 1, 1),
        ("ZFPMLB", "FLC999", 1, 1),
    ] {
        let text = format!("SOUS42 KMLB 280100\n{afos}\n{areas}-280159-\nTIDE INFORMATION\n");
        let q = common::inline(&format!("{afos}.TXT"), text.as_bytes()).extraction_quality();
        assert_eq!(
            (q.ugc_identifiers, q.unknown_ugc_identifiers),
            (total, unknown),
            "{afos} {areas}"
        );
    }
}

const CLI_FIXTURE: &[u8] = include_bytes!("fixtures/products/specialized/cli/CLI-CLIDSM.txt");
const CANCELLATION_FIXTURE: &[u8] =
    include_bytes!("fixtures/products/generic/flood_warning/FLWCAE-1.txt");
const UNKNOWN_UGC_FIXTURE: &[u8] =
    include_bytes!("fixtures/products/generic/red_flag_warning/RFWBOI_fakeugc.txt");
const ERO_UNRESOLVED_FIXTURE: &[u8] =
    include_bytes!("fixtures/products/specialized/ero/202107132156-KWBC-FOUS30-RBG94E.txt");
const UNSTRUCTURED_FIXTURE: &[u8] =
    b"000\nNOUS61 KBOX 022101\nADWBOX\nAdministrative Message for NWWS\n";
const UNSUPPORTED_FIXTURE: &[u8] = include_bytes!(
    "fixtures/products/wmo/canadian_severe_thunderstorm_warning_bulletin/SVRW11CN.txt"
);
const MALFORMED_FIXTURE: &[u8] =
    include_bytes!("fixtures/products/specialized/lsr/LSR-LSR_empty.txt");

#[test]
fn mixed_issue_totals_partition_source_contradictions_without_changing_outcomes() {
    let reference = "2026-12-28T06:44:00Z".parse().expect("reference time");
    let aag = emwin_parser::enrich_product_at(
        "AAGAAK.TXT",
        b"FXUS99 PAFC 280145\nAAGAAK\nGuidance for: PAAK (Atka, AK) issued at 0145 UTC 28 Dec 2027\nForecast period: bad\nWinds: calm\nForecast period: 0400 to 0500 UTC 28 December 2026\nForecast type: TEMPORARY: less than half\nWinds: missing\nVisibility: 6 or more sm\nCeiling: 5000 feet AGL\nClouds: overcast\nWeather: -SHSN (light snow showers)",
        reference,
    );
    let shef = emwin_parser::enrich_product_at(
        "FTPCAR.TXT",
        b"FOUS81 KCAR 280644\nFTPCAR\n.E MEZ001 0705 Z DH21/DC2207060229/TAIFZZZ/DIH3/\n.E1 71/63\n.E MEZ002 0705 Z DH21/DC2207060229/TAIFZZZ/DIH3/52",
        reference,
    );
    let clean = emwin_parser::enrich_product_at("CLIDSM.txt", CLI_FIXTURE, reference);

    let aag_quality = aag.extraction_quality();
    assert_eq!(
        (
            aag_quality.issues,
            aag_quality.source_contradictions,
            aag_quality.parse_issues
        ),
        (2, 1, 1)
    );
    assert_eq!(aag_quality.outcome, ExtractionOutcome::Partial);
    let shef_quality = shef.extraction_quality();
    assert_eq!(
        (
            shef_quality.issues,
            shef_quality.source_contradictions,
            shef_quality.parse_issues
        ),
        (1, 1, 0)
    );
    assert_eq!(shef_quality.outcome, ExtractionOutcome::Partial);
    let clean_quality = clean.extraction_quality();
    assert_eq!(
        (
            clean_quality.issues,
            clean_quality.source_contradictions,
            clean_quality.parse_issues
        ),
        (0, 0, 0)
    );
    assert_eq!(clean_quality.outcome, ExtractionOutcome::Parsed);

    let mut metrics = ExtractionMetrics::default();
    for quality in [&clean_quality, &aag_quality, &shef_quality] {
        metrics.record(quality);
    }
    assert_eq!(
        (
            metrics.totals.parsed,
            metrics.totals.partial,
            metrics.totals.products_with_issues_total,
            metrics.totals.issues_total,
            metrics.totals.source_contradictions_total,
            metrics.totals.parse_issues_total,
        ),
        (1, 2, 2, 3, 2, 1)
    );
    let aag_metrics = &metrics.families["aag_bulletin"];
    assert_eq!(
        (
            aag_metrics.partial,
            aag_metrics.issues_total,
            aag_metrics.source_contradictions_total,
            aag_metrics.parse_issues_total,
        ),
        (1, 2, 1, 1)
    );
    let shef_metrics = &metrics.families["shef_bulletin"];
    assert_eq!(
        (
            shef_metrics.partial,
            shef_metrics.issues_total,
            shef_metrics.source_contradictions_total,
            shef_metrics.parse_issues_total,
        ),
        (1, 1, 1, 0)
    );
}

#[test]
fn source_contradiction_partition_uses_exact_issue_codes() {
    let mut enrichment = common::inline("CLIDSM.txt", CLI_FIXTURE);
    assert!(enrichment.issues.is_empty());
    for code in [
        "aag_temporal_conflict",
        "shef_creation_date_mismatch",
        "aag_temporal_conflict_extra",
        "shef_creation_date_mismatch_extra",
        "aag_",
        "shef_creation_date",
    ] {
        enrichment.issues.push(ProductParseIssue {
            kind: "test",
            code,
            message: String::new(),
            line: None,
        });
    }
    let quality = enrichment.extraction_quality();
    assert_eq!(quality.issues, 6);
    assert_eq!(quality.source_contradictions, 2);
    assert_eq!(quality.parse_issues, 4);
    assert_eq!(quality.outcome, ExtractionOutcome::Partial);
}

#[test]
fn legacy_metrics_fields_default_partition_totals_to_zero() {
    let metrics: FamilyExtractionMetrics = serde_json::from_value(serde_json::json!({
        "parsed": 2,
        "products_with_issues_total": 1,
        "issues_total": 4,
        "partial": 1,
        "unstructured": 0,
        "unsupported": 0,
        "malformed": 0,
        "unknown": 0,
        "expected_extraction_total": 3,
        "required_geometry_total": 0,
        "missing_required_geometry_total": 0,
        "ugc_identifiers_total": 0,
        "unknown_ugc_identifiers_total": 0,
        "unresolved_stations_total": 0,
        "metar_source_reports_total": 0,
        "metar_matched_reports_total": 0,
        "metar_missing_reports_total": 0
    }))
    .expect("legacy metrics should deserialize");
    assert_eq!(metrics.parsed, 2);
    assert_eq!(metrics.products_with_issues_total, 1);
    assert_eq!(metrics.issues_total, 4);
    assert_eq!(metrics.source_contradictions_total, 0);
    assert_eq!(metrics.parse_issues_total, 0);
    assert_eq!(metrics.synopsis_ugc_identifiers_total, 0);
}

#[test]
fn classifies_clean_parsed_fixture() {
    let enrichment = common::inline("CLIDSM.txt", CLI_FIXTURE);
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
fn flood_product_without_a_forecast_point_has_no_unresolved_station() {
    let raw = b"395\nWGUS66 KEKA 272247\nFFAEKA\n\nCAZ103-104-106-280700-\n/O.NEW.KEKA.FA.A.0003.261228T1500Z-261229T0000Z/\n/00000.0.ER.000000T0000Z.000000T0000Z.000000T0000Z.OO/\n";
    let enrichment = common::inline("FFAEKA.txt", raw);
    assert!(enrichment.issues.is_empty(), "{:?}", enrichment.issues);
    let quality = enrichment.extraction_quality();
    assert_eq!(quality.unresolved_stations, 0);
    assert_eq!(quality.outcome, ExtractionOutcome::Parsed);
}

#[test]
fn river_cancellation_needs_no_storm_polygon() {
    let enrichment = common::inline("FLWCAE-1.txt", CANCELLATION_FIXTURE);
    let quality = enrichment.extraction_quality();

    assert_eq!(quality.outcome, ExtractionOutcome::Partial);
    assert_eq!(quality.family, "nws_text_product");
    assert!(quality.expected_extraction);
    assert_eq!(quality.required_geometry, 0);
    assert_eq!(quality.missing_required_geometry, 0);
    assert_eq!(quality.ugc_identifiers, 2);
    assert_eq!(quality.unknown_ugc_identifiers, 0);
    assert_eq!(quality.unresolved_stations, 0);
}

#[test]
fn hanford_local_dispatch_groups_resolve_names_without_geometry() {
    let raw = b"777\nFNUS86 KHNX 280611\nFWLHNX\n\nECCDA DISCUSSIONS\nNATIONAL WEATHER SERVICE SAN JOAQUIN VALLEY - HANFORD CA\n1011 PM PST SUN DEC 27 2026\n\nECC019-290015-\nMARIPOSA-\nDISCUSSION FOR MARIPOSA ECC DISPATCH\nECC021-290015-\nFRESNO-\nDISCUSSION FOR FRESNO ECC DISPATCH\nECC023-290015-\nVISALIA-\nDISCUSSION FOR VISALIA ECC DISPATCH\nECC025-290015-\nBAKERSFIELD-\nDISCUSSION FOR BAKERSFIELD ECC DISPATCH\nECC020-290015-\nYOSEMITE-\nDISCUSSION FOR YOSEMITE ECC DISPATCH\nECC022-290015-\nASH MOUNTAIN-\nDISCUSSION FOR ASH MOUNTAIN ECC DISPATCH\nECC026-290015-\nPORTERVILLE-\nDISCUSSION FOR PORTERVILLE ECC DISPATCH\n";
    let enrichment = common::inline("FWLHNX.TXT", raw);
    let keys = emwin_parser::summarize_product_v2(&enrichment).keys;
    assert!(keys.states.is_empty());
    assert_eq!(
        keys.ugc_codes,
        [
            "ECC019", "ECC020", "ECC021", "ECC022", "ECC023", "ECC025", "ECC026"
        ]
    );
    assert_eq!(enrichment.family, Some("nws_text_product"));
    assert!(enrichment.issues.is_empty(), "{:?}", enrichment.issues);
    let quality = enrichment.extraction_quality();
    assert_eq!(quality.outcome, ExtractionOutcome::Parsed);
    assert_eq!(
        (quality.ugc_identifiers, quality.unknown_ugc_identifiers),
        (7, 0)
    );
}

#[test]
fn fire_and_public_zone_metadata_follow_the_forecast_kind() {
    let forecast = |pil: &str, codes: &str| {
        let prefix = if pil == "FWF" { "FN" } else { "FP" };
        let raw = format!("000\n{prefix}US51 KCAR 271200\n{pil}CAR\n\n{codes}-281200-\n");
        common::inline(&format!("{pil}CAR.TXT"), raw.as_bytes())
    };
    let fw = forecast(
        "FWF",
        "MEZ101-102-103-105-106-108-112-113-114-UTZ478>484-488-489-492>498-GAZ216>219-238>241-SCZ147>152",
    );
    let quality = fw.extraction_quality();
    assert_eq!(
        (quality.ugc_identifiers, quality.unknown_ugc_identifiers),
        (39, 0)
    );
    let area = |product: emwin_parser::ProductEnrichment, state: &str| {
        let section = &product
            .body
            .as_ref()
            .unwrap()
            .as_generic()
            .unwrap()
            .ugc
            .as_ref()
            .unwrap()[0];
        assert!(section.fire_zones.is_empty());
        section.zones[state][0].clone()
    };
    let maine = area(fw, "ME");
    assert_eq!(
        (maine.id, maine.name, maine.lat),
        (101, Some("Quebec-Maine Borderlands"), Some(46.6925))
    );
    assert_eq!(area(forecast("ZFP", "MEZ101"), "ME").name, None);
    let akq = forecast("ZFP", "VAZ528>531");
    assert_eq!(akq.extraction_quality().unknown_ugc_identifiers, 0);
    assert_eq!(area(akq, "VA").name, Some("Isle of Wight"));
}

#[test]
fn classifies_partial_unknown_ugc_fixture() {
    let enrichment = common::inline("RFWBOI.TXT", UNKNOWN_UGC_FIXTURE);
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
    let enrichment = common::inline("RBG94E.TXT", ERO_UNRESOLVED_FIXTURE);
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
    let enrichment = common::inline("ADWBOX.TXT", UNSTRUCTURED_FIXTURE);
    let quality = enrichment.extraction_quality();

    assert_eq!(quality.outcome, ExtractionOutcome::Unstructured);
    assert_eq!(quality.family, "nws_text_product");
    assert!(!quality.expected_extraction);
}

#[test]
fn classifies_unsupported_fixture() {
    let enrichment = common::inline("SVRW11CN.TXT", UNSUPPORTED_FIXTURE);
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
    let enrichment = common::inline("LSRMAF.TXT", MALFORMED_FIXTURE);
    let quality = enrichment.extraction_quality();

    assert_eq!(quality.outcome, ExtractionOutcome::Malformed);
    assert_eq!(quality.family, "lsr_bulletin");
    assert!(quality.expected_extraction);
}

#[test]
fn classifies_unknown_payload() {
    let enrichment = common::inline("UNKNOWN.BIN", b"payload");
    let quality = enrichment.extraction_quality();

    assert_eq!(quality.outcome, ExtractionOutcome::Unknown);
    assert_eq!(quality.family, "unknown");
    assert!(!quality.expected_extraction);
}

#[test]
fn metrics_group_outcomes_by_bounded_family_and_totals() {
    let mut metrics = ExtractionMetrics::default();
    let mut record = |filename: &str, bytes: &[u8]| {
        let enrichment = common::inline(filename, bytes);
        metrics.record(&enrichment.extraction_quality());
    };
    record("CLIDSM.txt", CLI_FIXTURE);
    record("FLWCAE-1.txt", CANCELLATION_FIXTURE);
    record("RFWBOI.TXT", UNKNOWN_UGC_FIXTURE);
    record("RBG94E.TXT", ERO_UNRESOLVED_FIXTURE);
    record("ADWBOX.TXT", UNSTRUCTURED_FIXTURE);
    record("SVRW11CN.TXT", UNSUPPORTED_FIXTURE);
    record("LSRMAF.TXT", MALFORMED_FIXTURE);
    record("UNKNOWN.BIN", b"payload");

    let text = metrics.families["nws_text_product"].clone();
    assert_eq!(
        text,
        FamilyExtractionMetrics {
            partial: 2,
            products_with_issues_total: 1,
            issues_total: 1,
            parse_issues_total: 1,
            unstructured: 1,
            expected_extraction_total: 2,

            ugc_identifiers_total: 4,
            unknown_ugc_identifiers_total: 2,
            unresolved_stations_total: 0,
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
    assert_eq!(metrics.totals.required_geometry_total, 1);
    assert_eq!(metrics.totals.missing_required_geometry_total, 1);
    assert_eq!(metrics.totals.unresolved_stations_total, 1);
    assert_eq!(metrics.families.len(), 6);
    assert!(
        metrics
            .families
            .keys()
            .all(|family| !family.contains("RFWBOI") && !family.contains("CLIDSM"))
    );
}

#[test]
fn active_storm_warnings_need_a_polygon_even_without_recognized_counties() {
    let quality=common::inline("SVROAX.TXT",b"000\nWUUS53 KOAX 051200\nSVROAX\n\nNEC001-051300-\n/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\n").extraction_quality();
    assert_eq!(quality.required_geometry, 1);
    assert_eq!(quality.missing_required_geometry, 1);
    assert_eq!(quality.outcome, ExtractionOutcome::Partial);
}
