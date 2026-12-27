mod common;

use common::{assert_family, assert_specialized, enrich, fixture_cases};
use emwin_parser::{ProductArtifact, ShefFormat, ShefValue, enrich_product};

#[test]
fn shef_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "shef") {
        let enrichment = enrich(&case);
        let artifact = assert_specialized(
            &enrichment,
            "shef_bulletin",
            &case,
            &["invalid_shef_bulletin"],
        );
        let bulletin = artifact
            .as_shef()
            .unwrap_or_else(|| panic!("{} -> expected SHEF artifact", case.name));
        assert!(
            !bulletin.observations.is_empty(),
            "{} -> expected SHEF observations",
            case.name
        );
        for observation in &bulletin.observations {
            assert!(
                !observation.station.trim().is_empty(),
                "{} -> expected station identity",
                case.name
            );
            assert!(
                !observation.parameter.trim().is_empty(),
                "{} -> expected parameter code",
                case.name
            );
        }
        if case.name.contains("RR6TOP") {
            assert_eq!(bulletin.observations.len(), 4);
            assert_eq!(bulletin.observations[0].format, ShefFormat::E);
            assert_eq!(bulletin.observations[2].value, ShefValue::Missing);
            assert_eq!(
                bulletin.observations[1].observed_at.as_deref(),
                Some("2026-10-20T12:15:00+00:00")
            );
        }
        if case.name.contains("RR71V4") {
            assert_eq!(bulletin.observations.len(), 1);
            assert_eq!(
                bulletin.observations[0].observed_at.as_deref(),
                Some("2026-12-20T05:00:00+00:00")
            );
            assert_eq!(
                bulletin.observations[0].value,
                ShefValue::Measured { value: 0.0 }
            );
        }
        if case.name.contains("RRAEAX") {
            assert_eq!(bulletin.observations.len(), 3);
            assert_eq!(bulletin.observations[0].parameter, "HG");
            assert_eq!(bulletin.observations[0].units.as_deref(), Some("ft"));
            assert_eq!(
                bulletin.observations[0].observed_at.as_deref(),
                Some("2026-11-20T08:00:00+00:00")
            );
        }
        if case.name.contains("RRMTOP") {
            assert_eq!(bulletin.observations.len(), 8);
            assert!(
                bulletin
                    .observations
                    .iter()
                    .any(|observation| observation.value == ShefValue::Missing),
                "{} -> expected preserved missing value",
                case.name
            );
        }
        if case.name.contains("RRSTWC") {
            assert_eq!(bulletin.observations.len(), 3);
            assert_eq!(bulletin.observations[0].station, "BCSA3");
            assert_eq!(bulletin.observations[0].parameter, "PPHRG");
            assert_eq!(bulletin.observations[0].physical_element, "PP");
        }
    }
}

#[test]
fn non_shef_rrm_body_keeps_generic_classification_and_ugc_body() {
    let body = b"000 \nSRUS43 KSEW 281758\nRRMSEW\nMiscellaneous Hydrologic Report\nNational Weather Service Seattle WA\nNYZ032-033-281900-\nPrecipitation amounts in Western Washington\n";
    let enrichment = enrich_product("RRMSEW.TXT", body);
    assert_eq!(enrichment.family, Some("nws_text_product"));
    assert_eq!(enrichment.title, Some("Miscellaneous Hydrologic Data"));
    assert!(enrichment.parsed.is_none());
    assert!(
        enrichment
            .body
            .as_ref()
            .and_then(|body| body.as_generic())
            .and_then(|body| body.ugc.as_ref())
            .is_some(),
        "expected UGC body to remain available: {:#?}",
        enrichment.body
    );
}

#[test]
fn rra_shef_body_preserves_catalog_ugc_extraction() {
    let body = b"000 \nSRUS73 KEAX 200800\nRRAEAX\n.A EGTM7 1120 Z DH08/HG 5.75/PP 2.15\nCAZ034-035-200900-\n";
    let enrichment = enrich_product("202611200800-KEAX-SRUS73-RRAEAX.txt", body);
    assert_eq!(enrichment.family, Some("shef_bulletin"));
    assert!(
        enrichment
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_shef)
            .is_some()
    );
    assert!(
        enrichment
            .body
            .as_ref()
            .and_then(|body| body.as_generic())
            .and_then(|body| body.ugc.as_ref())
            .is_some(),
        "expected RRA generic UGC body to remain available: {:#?}",
        enrichment.body
    );
}

#[test]
fn malformed_shef_keeps_family_and_specific_issue() {
    let body = b"000 \nSRUS73 KDMX 200500\nRR71V4\n.A RRA 1220 Z\n";
    let enrichment = enrich_product("202612200500-KDMX-SRUS73-RR71V4.txt", body);
    assert_family(
        &enrichment,
        "shef_bulletin",
        &common::FixtureCase {
            path: std::path::PathBuf::from("RR71V4.txt"),
            name: "RR71V4.txt".to_string(),
            bytes: Vec::new(),
        },
    );
    assert!(enrichment.parsed.is_none());
    assert!(
        enrichment
            .issues
            .iter()
            .any(|issue| issue.code == "invalid_shef_statement"),
        "issues={:?}",
        enrichment.issues
    );
}
