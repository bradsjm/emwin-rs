mod common;

use common::{assert_family, assert_generic_body, assert_vtec_body, enrich, fixture_cases};
use emwin_parser::WindHailKind;

#[test]
fn cap_xml_corpus_preserves_text_identity_and_projects_body() {
    for case in fixture_cases("generic", "cap_xml") {
        let enrichment = enrich(&case);
        assert_family(&enrichment, "nws_text_product", &case);
        assert_eq!(
            enrichment.pil.as_deref(),
            Some("CAP"),
            "{} -> expected CAP PIL",
            case.name
        );
        assert!(
            enrichment.parsed.is_none(),
            "{} -> expected CAP to remain a generic-body projection",
            case.name
        );

        if case
            .bytes
            .windows(b"<valueName>VTEC</valueName>".len())
            .any(|window| window == b"<valueName>VTEC</valueName>")
        {
            assert_vtec_body(&enrichment, &case);
        } else {
            assert_generic_body(&enrichment, &case);
        }
    }
}

#[test]
fn cap_xml_corpus_projects_expected_spot_checks() {
    for case in fixture_cases("generic", "cap_xml") {
        let enrichment = enrich(&case);

        match case.name.as_str() {
            "CAPMEG.TXT" => {
                let body = enrichment
                    .body
                    .as_ref()
                    .and_then(|body| body.as_vtec_event())
                    .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
                assert!(
                    body.segments
                        .iter()
                        .any(|segment| { segment.vtec.iter().any(|code| code.action == "CAN") }),
                    "{} -> expected a cancel VTEC action",
                    case.name
                );
            }
            "CAPPAH.TXT" => {
                let body = enrichment
                    .body
                    .as_ref()
                    .and_then(|body| body.as_vtec_event())
                    .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
                let segment = body
                    .segments
                    .first()
                    .unwrap_or_else(|| panic!("{} -> expected at least one segment", case.name));
                assert!(
                    !segment.polygons.is_empty(),
                    "{} -> expected projected CAP polygon",
                    case.name
                );
                assert!(
                    !segment.time_mot_loc.is_empty(),
                    "{} -> expected projected event motion",
                    case.name
                );
            }
            "CAPCRP.TXT" => {
                let body = enrichment
                    .body
                    .as_ref()
                    .and_then(|body| body.as_vtec_event())
                    .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
                let cap = body.cap.as_ref().expect("expected CAP metadata");
                assert_eq!(cap.status.as_deref(), Some("Actual"));
                assert!(!cap.is_test());
                assert_eq!(cap.msg_type.as_deref(), Some("Update"));
                assert_eq!(cap.scope.as_deref(), Some("Public"));
                assert_eq!(cap.references.len(), 2);
                let wire = serde_json::to_value(&enrichment.body).unwrap();
                assert_eq!(wire["cap"]["status"], "Actual");
                assert_eq!(wire["cap"]["references"].as_array().unwrap().len(), 2);
                assert_eq!(wire["cap"]["infos"][0]["areas"][0]["segment_index"], 0);
                assert!(
                    cap.infos[0]
                        .areas
                        .first()
                        .is_some_and(|area| area.segment_index == Some(0))
                );
            }
            "CAPJAN.TXT" => {
                let body = enrichment
                    .body
                    .as_ref()
                    .and_then(|body| body.as_vtec_event())
                    .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
                let entries = &body.segments[0].wind_hail;
                let wind_threat = entries
                    .iter()
                    .find(|entry| entry.kind == WindHailKind::WindThreat)
                    .expect("expected wind threat");
                assert_eq!(
                    serde_json::to_value(wind_threat.threat).expect("threat serializes"),
                    serde_json::json!("radar_indicated")
                );
                let wind_gust = entries
                    .iter()
                    .find(|entry| entry.kind == WindHailKind::MaxWindGust)
                    .expect("expected max wind gust");
                assert_eq!(wind_gust.guaranteed_lower_bound(), Some(60.0));
                let hail_size = entries
                    .iter()
                    .find(|entry| entry.kind == WindHailKind::MaxHailSize)
                    .expect("expected max hail size");
                assert_eq!(hail_size.guaranteed_lower_bound(), Some(0.88));
            }
            "CAPWBC.TXT" => {
                assert!(
                    enrichment
                        .issues
                        .iter()
                        .all(|issue| issue.code != "cap_mixed_projection_omitted"),
                    "{} -> expected no mixed-projection issue for keepalive CAP",
                    case.name
                );
                let body = enrichment
                    .body
                    .as_ref()
                    .and_then(|body| body.as_generic())
                    .unwrap_or_else(|| panic!("{} -> expected generic body", case.name));
                let cap = body.cap.as_ref().expect("expected CAP metadata");
                assert_eq!(
                    cap.identifier.as_deref(),
                    Some("urn:oid:2.49.0.1.840.0-KEEPALIVE-31517")
                );
                assert_eq!(cap.sender.as_deref(), Some("w-nws.webmaster@noaa.gov"));
                assert_eq!(cap.sent.as_deref(), Some("2026-03-16T01:57:42-00:00"));
                assert_eq!(cap.status.as_deref(), Some("Test"));
                assert!(cap.is_test());
                assert_eq!(cap.msg_type.as_deref(), Some("Alert"));
                assert_eq!(cap.scope.as_deref(), Some("Public"));
            }
            _ => {}
        }
    }
}
