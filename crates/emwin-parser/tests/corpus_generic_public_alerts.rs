mod common;

use common::{assert_family, assert_vtec_body, enrich, fixture_cases};
use emwin_parser::{BodyExtractorId, WindHailKind, text_product_catalog_entry};

#[test]
fn helene_local_statement_identifies_the_cyclone() {
    for case in fixture_cases("generic", "tropical_cyclone_watch_warning") {
        let product = enrich(&case);
        let storm = product
            .body
            .as_ref()
            .and_then(|body| body.as_vtec_event())
            .and_then(|body| body.cyclone.as_ref())
            .expect("TCV header");
        assert_eq!(
            (storm.id.as_str(), storm.name.as_str()),
            ("AL092024", "Helene")
        );
    }
}

#[test]
fn warning_tags_require_independent_declarations() {
    for (family, name, threat, emergency) in [
        (
            "tornado_warning",
            "TOROAX-2.txt",
            "CATASTROPHIC",
            Some(true),
        ),
        (
            "tornado_warning",
            "TOR_emergency.txt",
            "CATASTROPHIC",
            Some(true),
        ),
        ("tornado_warning", "TORtag.txt", "SIGNIFICANT", Some(false)),
        (
            "flash_flood_warning",
            "FFW-FFW_tags.txt",
            "CATASTROPHIC",
            None,
        ),
        (
            "flash_flood_warning",
            "FFW-FFWFFC_1.txt",
            "CATASTROPHIC",
            Some(true),
        ),
        (
            "severe_thunderstorm_warning",
            "SVR-SVRPSR_IBW1.txt",
            "CONSIDERABLE",
            None,
        ),
    ] {
        let case = fixture_cases("generic", family)
            .into_iter()
            .find(|c| c.path.ends_with(name))
            .unwrap();
        let body = enrich(&case).body.unwrap();
        let v = &body.as_vtec_event().unwrap().segments[0].vtec[0];
        assert_eq!(
            (v.damage_threat.as_deref(), v.emergency),
            (Some(threat), emergency),
            "{name}"
        );
    }
}

#[test]
fn watch_county_notification_corpus_uses_vtec_event_body() {
    for case in fixture_cases("generic", "watch_county_notification") {
        let enrichment = enrich(&case);
        assert_vtec_body(&enrichment, &case);
    }
}

#[test]
fn snow_squall_warning_corpus_uses_vtec_event_body() {
    for case in fixture_cases("generic", "snow_squall_warning") {
        let enrichment = enrich(&case);
        assert_vtec_body(&enrichment, &case);
    }
}

#[test]
fn special_weather_statement_corpus_preserves_generic_text_body() {
    let entry = text_product_catalog_entry("SPS").expect("expected SPS catalog entry");
    assert!(entry.extractors.contains(&BodyExtractorId::WindHail));

    for case in fixture_cases("generic", "special_weather_statement") {
        let enrichment = enrich(&case);
        assert_family(&enrichment, "nws_text_product", &case);
        assert!(
            enrichment.body.is_some(),
            "{} -> expected parsed body for special weather statement",
            case.name
        );

        let expected = match case.name.as_str() {
            "SPS-SPSBMX_IBW1.txt" => Some((0.88, Some(40.0))),
            "SPS-SPSBMX_IBW2.txt" => Some((0.0, None)),
            "SPS-SPSBMX_IBW3.txt" => Some((0.25, Some(50.0))),
            _ => None,
        };
        if let Some((expected_hail, expected_wind)) = expected {
            let generic = enrichment
                .body
                .as_ref()
                .and_then(|body| body.as_generic())
                .unwrap_or_else(|| panic!("{} -> expected generic body", case.name));
            let entries = generic
                .wind_hail
                .as_ref()
                .unwrap_or_else(|| panic!("{} -> expected wind/hail entries", case.name));
            let hail_size = entries
                .iter()
                .find(|entry| entry.kind == WindHailKind::MaxHailSize)
                .unwrap_or_else(|| panic!("{} -> expected max hail size", case.name));
            assert_eq!(
                hail_size.guaranteed_lower_bound(),
                Some(expected_hail),
                "{} -> hail lower bound",
                case.name
            );
            let wind_gust = entries
                .iter()
                .find(|entry| entry.kind == WindHailKind::MaxWindGust)
                .unwrap_or_else(|| panic!("{} -> expected max wind gust", case.name));
            assert_eq!(
                wind_gust.guaranteed_lower_bound(),
                expected_wind,
                "{} -> wind lower bound",
                case.name
            );
        }
    }
}

#[test]
fn vtec_regression_corpus_keeps_text_products_classified() {
    for case in fixture_cases("generic", "vtec_regression") {
        let enrichment = enrich(&case);
        assert_family(&enrichment, "nws_text_product", &case);
        assert!(
            enrichment.body.is_some() || !enrichment.issues.is_empty(),
            "{} -> expected parsed body or explicit issues",
            case.name
        );
        if case.name == "vtec-damaged-segments.txt" {
            assert!(
                enrichment
                    .issues
                    .iter()
                    .any(|issue| issue.code == "invalid_vtec_etn"),
                "{} -> expected malformed VTEC diagnostic",
                case.name
            );
            assert!(
                enrichment
                    .issues
                    .iter()
                    .any(|issue| issue.code == "invalid_ugc_format"),
                "{} -> expected unfinished UGC diagnostic",
                case.name
            );
            let body = enrichment
                .body
                .as_ref()
                .and_then(|body| body.as_vtec_event())
                .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
            assert_eq!(body.segments.len(), 1);
            assert_eq!(body.segments[0].segment_index, 0);
            assert_eq!(body.segments[0].vtec[0].etn, 2);
            let entries = &body.segments[0].wind_hail;
            assert!(entries.iter().any(|entry| {
                entry.kind == WindHailKind::WindThreat
                    && entry.guaranteed_lower_bound().is_none()
                    && serde_json::to_value(entry.threat).expect("threat serializes")
                        == serde_json::json!("observed")
            }));
            let hail_size = entries
                .iter()
                .find(|entry| entry.kind == WindHailKind::MaxHailSize)
                .expect("expected max hail size");
            assert_eq!(hail_size.guaranteed_lower_bound(), None);
            let wind_gust = entries
                .iter()
                .find(|entry| entry.kind == WindHailKind::MaxWindGust)
                .expect("expected max wind gust");
            assert_eq!(wind_gust.guaranteed_lower_bound(), Some(60.0));
        }
    }
}
