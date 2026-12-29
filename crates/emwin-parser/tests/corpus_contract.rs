//! Contract: recognize before decoding, then reject only the damaged unit and its dependents.

use emwin_parser::{detail_product_v2, enrich_product, enrich_product_at, summarize_product_v2};

const OAX: &str = include_str!("fixtures/products/generic/tornado_warning/TOROAX-1.txt");

fn warning(source: &str) -> emwin_parser::ProductEnrichment {
    enrich_product_at(
        "TOROAX-1.txt",
        source.as_bytes(),
        "2024-04-26T22:18:00Z".parse().unwrap(),
    )
}

#[test]
fn transport_and_label_spacing_do_not_change_warning_semantics() {
    for variation in [
        OAX.replace('\n', "\r\n"),
        OAX.replace('\n', "\r\r\n"),
        OAX.replace('\n', "\r"),
        OAX.replace("200DEG 39KT", "200 DEG   39 KT"),
        format!("\x01\r\n{OAX}\x03\0\0"),
    ] {
        let result = warning(&variation);
        assert!(result.issues.is_empty());
        let segments = &result
            .body
            .as_ref()
            .unwrap()
            .as_vtec_event()
            .unwrap()
            .segments;
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].vtec[0].action, "CAN");
        assert_eq!(segments[1].vtec[0].action, "CON");
        for segment in segments {
            assert_eq!(segment.time_mot_loc[0].speed_kt, 39);
            assert_eq!(segment.polygons[0].points.len(), 5);
        }
    }
}

#[test]
fn damaged_geometry_does_not_move_to_another_warning_segment() {
    for (from, to, polygon, code) in [
        (
            "4128 9568",
            "4128 9568 4199",
            false,
            "invalid_time_mot_loc_coordinate_count",
        ),
        (
            "9569 4118",
            "95694118",
            true,
            "invalid_latlon_coordinate_format",
        ),
        (
            "9569 4118",
            "95 69 4118",
            true,
            "invalid_latlon_coordinate_format",
        ),
        (
            "4128 9568",
            "4128 95\0 68",
            false,
            "invalid_time_mot_loc_coordinate_format",
        ),
        ("200DEG", "361DEG", false, "invalid_time_mot_loc_direction"),
    ] {
        let result = warning(&OAX.replacen(from, to, 1));
        let summary = summarize_product_v2(&result);
        let detail = detail_product_v2(&result);
        let body = detail.body.as_ref().unwrap().as_vtec_event().unwrap();
        let [first, second] = body.segments.as_slice() else {
            panic!("segment boundary lost")
        };
        assert_eq!(first.vtec[0].action, "CAN");
        assert_eq!(first.ugc_sections[0].counties["IA"][0].id, 129);
        assert_eq!(second.vtec[0].action, "CON");
        assert_eq!(second.ugc_sections[0].counties["IA"][0].id, 155);
        assert_eq!(second.time_mot_loc[0].points, [(41.28, -95.68)]);
        assert_eq!(second.time_mot_loc[0].direction_degrees, 200);
        assert_eq!(second.time_mot_loc[0].speed_kt, 39);
        assert_eq!(
            second.time_mot_loc[0].time_utc.to_rfc3339(),
            "2024-04-26T22:17:00+00:00"
        );
        assert_eq!(first.polygons.is_empty(), polygon, "{to}");
        assert_ne!(first.time_mot_loc.is_empty(), polygon, "{to}");
        assert_eq!(summary.facets.latlon_count, if polygon { 1 } else { 2 });
        assert_eq!(
            summary.facets.time_mot_loc_count,
            if polygon { 2 } else { 1 }
        );
        assert!(
            detail
                .issues
                .iter()
                .any(|issue| issue.code == code && issue.line.is_some()),
            "{to}: {:?}",
            detail.issues
        );
    }
}

#[test]
fn missing_clock_is_distinct_from_invalid_summary_or_observation_syntax() {
    let station = "KCQC DS 2100 10/03 631553/ 400627// 63/ 40//9671608/T/00/00/00/T/00/00/00/00/00/00/00/00/00/00/00/00/00/00/00/00/00/-/-/-/-/28282059/29431531";
    for (family, bulletin) in [
        (
            "dsm_bulletin",
            format!("CXUS45 KABQ 110415\nDSMCQC\n{station}"),
        ),
        ("dsm_bulletin", format!("CXUS45 KABQ 110415\n{station}")),
        (
            "shef_bulletin",
            "SRUS44 KTUA 280553\nRRMTUA\n.A THCO2 1228 Z DH06/HG 1".to_owned(),
        ),
    ] {
        let result = enrich_product("undated.txt", bulletin.as_bytes());
        assert_eq!(result.family, Some(family));
        assert!(result.parsed.is_none());
        assert!(
            result
                .issues
                .iter()
                .any(|i| i.code == "missing_reference_time"),
            "{:?}",
            result.issues
        );
    }
}

#[test]
fn embedded_motion_needs_a_clock_even_when_not_line_aligned() {
    let text =
        b"WWUS83 KOAX 262218\nSPSOAX\nBULLETIN Time...Mot...Loc 2217Z 200DEG 39KT 4128 9568\n";
    let result = enrich_product("SPSOAX.txt", text);
    assert!(
        result
            .issues
            .iter()
            .any(|i| i.code == "missing_reference_time" && i.kind == "time_mot_loc_parse"),
        "{:?}",
        result.issues
    );
}

#[test]
fn unknown_clock_never_invents_a_warning_date() {
    let result = enrich_product("TOROAX.txt", OAX.as_bytes());
    assert!(
        result
            .issues
            .iter()
            .any(|issue| issue.code.contains("reference_time"))
    );
    assert!(!serde_json::to_string(&result).unwrap().contains("1970-"));
}

#[test]
fn delivered_reports_preserve_local_variants_and_reject_packet_damage() {
    let flood = enrich_product_at(
        "FLWAKQVA.TXT",
        include_bytes!("fixtures/products/generic/flood_warning/FLWAKQVA.TXT"),
        "2026-12-29T13:45:19Z".parse().unwrap(),
    );
    let segments = &flood
        .body
        .as_ref()
        .unwrap()
        .as_vtec_event()
        .unwrap()
        .segments;
    assert_eq!(
        segments
            .iter()
            .map(|s| s.polygons.len())
            .collect::<Vec<_>>(),
        [1, 1, 0]
    );
    assert!(
        flood
            .issues
            .iter()
            .any(|issue| issue.code == "invalid_latlon_coordinate_format")
    );
    for (bytes, station, visibility) in [
        (
            include_bytes!("fixtures/products/wmo/metar_collective/SAHOURLY-1452.TXT").as_slice(),
            "KLOT",
            "4 SM",
        ),
        (
            include_bytes!("fixtures/products/wmo/metar_collective/SAHOURLY-1450.TXT").as_slice(),
            "KASG",
            "<1/4SM",
        ),
    ] {
        let metar = enrich_product_at(
            "SAHOURLY.TXT",
            bytes,
            "2026-12-29T15:00:00Z".parse().unwrap(),
        );
        let reports = &metar.parsed.as_ref().unwrap().as_metar().unwrap().reports;
        let observation = reports.iter().find(|r| r.station == station).unwrap();
        assert_eq!(observation.visibility.as_deref(), Some(visibility));
    }
}

#[test]
fn reject_damaged_station_and_clock_but_keep_adjacent_reports() {
    let parsed = enrich_product_at(
        "collective.txt",
        include_bytes!("fixtures/products/wmo/metar_collective/collective.txt"),
        "2026-12-08T14:00:00Z".parse().unwrap(),
    );
    let reports = &parsed.parsed.as_ref().unwrap().as_metar().unwrap().reports;
    assert_eq!(reports.len(), 12);
    assert_eq!(reports[11].observation_time, "081354Z");
    let invalid: Vec<_> = parsed
        .issues
        .iter()
        .filter(|issue| issue.code == "invalid_metar_report")
        .map(|issue| issue.line.as_deref().unwrap())
        .collect();
    assert_eq!(
        invalid,
        [
            "QQQQ O81354Z AUTO 17027G37KT",
            "1QQQ 081354Z AUTO 17027G37KT"
        ]
    );
}

#[test]
fn fused_temperature_and_pressure_do_not_supply_partial_values() {
    let parsed = enrich_product_at(
        "SAHOURLY.TXT",
        include_bytes!("fixtures/products/wmo/metar_collective/SAHOURLY-1340.TXT"),
        "2026-12-29T13:40:02Z".parse().unwrap(),
    );
    let reports = &parsed.parsed.as_ref().unwrap().as_metar().unwrap().reports;
    let report = reports.iter().find(|r| r.station == "KGZL").unwrap();
    assert!(
        report.temperature_c.is_none() && report.dewpoint_c.is_none() && report.altimeter.is_none()
    );
    assert_eq!(report.visibility.as_deref(), Some("10SM"));
    assert_eq!(report.remarks.as_deref(), Some("AO2"));
}

#[test]
fn damaged_surface_wind_does_not_turn_an_observation_into_a_forecast() {
    let parsed = enrich_product_at(
        "SAHOURLY.TXT",
        include_bytes!("fixtures/products/wmo/metar_collective/SAHOURLY-1506.TXT"),
        "2026-12-29T15:06:03Z".parse().unwrap(),
    );
    let metar = parsed.parsed.as_ref().unwrap().as_metar().unwrap();
    assert_eq!(metar.reports.len(), 6);
    let report = &metar.reports[3];
    assert_eq!(report.station, "MHRO");
    assert!(report.wind.is_none());
    assert_eq!(report.visibility.as_deref(), Some("1500"));
    assert_eq!(report.temperature_c, Some(23));
    assert!(metar.embedded_forecasts.is_empty());
}

#[test]
fn malformed_taf_stays_in_its_recognized_family() {
    let parsed = warning("FTUS41 KOKX 262218\nTAF\nTAF KJFK 999999Z 9999/9999 12005KT P6SM SKC=\n");
    assert_eq!(parsed.family, Some("taf_bulletin"));
    assert!(parsed.parsed.is_none());
    assert!(parsed.body.is_none());
    assert!(!parsed.issues.is_empty());
}
