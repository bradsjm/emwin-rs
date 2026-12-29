mod common;

use common::{assert_family, assert_vtec_body, enrich, fixture_cases};

#[test]
fn warnings_match_transcribed_events_and_counties() {
    // Independent source expectations: one tuple per segment, in printed order.
    let expectations: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/warnings.json")).unwrap();
    let mut seen = 0;
    for family in ["tornado_warning", "severe_thunderstorm_warning"] {
        for case in fixture_cases("generic", family) {
            let parsed = enrich(&case);
            assert_family(&parsed, "nws_text_product", &case);
            let expected = expectations[&case.name]
                .as_array()
                .expect("case not reviewed");
            seen += 1;
            if expected.is_empty() {
                assert!(parsed.body.is_none(), "{}", case.name);
                continue;
            }
            let body = parsed
                .body
                .as_ref()
                .and_then(|body| body.as_vtec_event())
                .expect("missing warning body");
            assert_eq!(body.segments.len(), expected.len(), "{}", case.name);
            for (i, (segment, want)) in body.segments.iter().zip(expected).enumerate() {
                assert_eq!(segment.segment_index, i);
                let [code] = segment.vtec.as_slice() else {
                    panic!("{} event count", case.name)
                };
                let [section] = segment.ugc_sections.as_slice() else {
                    panic!("{} UGC count", case.name)
                };
                let counties = section
                    .counties
                    .iter()
                    .flat_map(|(state, areas)| {
                        areas
                            .iter()
                            .map(move |area| format!("{state}C{:03}", area.id))
                    })
                    .collect::<Vec<_>>();
                let signature = format!(
                    "{}.{}.{}.{}.{}.{:04}",
                    code.status,
                    code.action,
                    code.office,
                    code.phenomena,
                    code.significance,
                    code.etn
                );
                assert_eq!(
                    &serde_json::json!([
                        signature,
                        counties.join(" "),
                        segment.polygons.len(),
                        segment.time_mot_loc.len()
                    ]),
                    want,
                    "{} segment {i}",
                    case.name
                );
            }
        }
    }
    assert_eq!(seen, expectations.as_object().unwrap().len());
}

#[test]
fn severe_weather_statement_corpus_uses_vtec_event_body() {
    for case in fixture_cases("generic", "severe_weather_statement") {
        let enrichment = enrich(&case);
        assert_vtec_body(&enrichment, &case);
        if case.name == "SVSCTPPA.TXT" {
            let body = enrichment
                .body
                .as_ref()
                .and_then(|body| body.as_vtec_event())
                .unwrap_or_else(|| panic!("{} -> expected vtec event body", case.name));
            assert!(
                !body.segments.is_empty(),
                "{} -> expected segments",
                case.name
            );
            assert!(
                !body.segments[0].vtec.is_empty(),
                "{} -> expected VTEC entries",
                case.name
            );
            assert!(
                !body.segments[0].ugc_sections.is_empty(),
                "{} -> expected UGC sections",
                case.name
            );
            assert!(
                !body.segments[0].polygons.is_empty(),
                "{} -> expected polygons",
                case.name
            );
            assert!(
                !body.segments[0].time_mot_loc.is_empty(),
                "{} -> expected TIME...MOT...LOC entries",
                case.name
            );
        }
    }
}

#[test]
fn tornado_emergency_statement_corpus_uses_vtec_event_body() {
    for case in fixture_cases("generic", "tornado_emergency_statement") {
        let enrichment = enrich(&case);
        assert_vtec_body(&enrichment, &case);
    }
}
