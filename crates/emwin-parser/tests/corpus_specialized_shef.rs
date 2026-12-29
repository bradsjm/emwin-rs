//! Check real SHEF routing, readings and diagnostics independently of the replay baseline.
//! RRAHFO previously flagged two confirmed airport outages as malformed station rows.
//! Synthetic .B rows alone cannot establish the published note's wording or the full station count.
mod common;

use common::{assert_family, assert_specialized, enrich, fixture_cases};
use emwin_parser::{ProductArtifact, ShefFormat, ShefValue, enrich_product};

#[test]
fn empty_water_reports_require_a_complete_comment_envelope() {
    for (id, heading) in [
        ("RRMJAX", "6 MINUTE DEP"),
        ("RRMTAE", "ONE HOUR USGS"),
        ("RRMXYZ", "15 MINUTE COASTAL"),
        ("RRMABC", "WATER RESOURCES 15 MINUTE"),
    ] {
        let prefix = format!(
            "SRUS42 K{} 281232\n{id}\n:SHEF ENCODED {heading} WATER LEVEL DATA (NAVD88 DATUM)\n:SOURCE - USGS\n",
            &id[3..]
        );
        let decode = |tail: &str| common::inline("RRM.TXT", format!("{prefix}{tail}").as_bytes());
        let empty = decode("\n$$\n");
        assert_eq!(empty.family, Some("empty_hydrologic_report"));
        assert!(empty.issues.is_empty() && empty.parsed.is_none());
        assert!(!empty.extraction_quality().expected_extraction);
        assert_eq!(
            empty.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Unstructured
        );
        for tail in ["", "damaged\n$$", "$$\nextra", ".A BAD\n$$"] {
            assert_ne!(decode(tail).family, Some("empty_hydrologic_report"));
        }
        assert!(matches!(
            decode(".A GADS1 1228 Z DH12/HG 2.3\n$$").parsed,
            Some(ProductArtifact::Shef(_))
        ));
    }
}

#[test]
fn rainfall_tables_keep_durations_trace_and_missing_values() {
    let product=common::inline("RRMSEW.TXT",b"SRUS46 KSEW 280513\nRRMSEW\nPrecipitation amounts in Western Washington\n  North Lowlands... 1H 3H 6H 12H 24H 48H 72H\nNooksack River MSG 0.00 T 0.12 0.15 1 1.3\nBroken MSG 0 0\nHighlands\nSouth 1H 3H 6H 12H 24H 48H 72H\nAbernathy RAWS ' 0 0 0 T T 0.19 0.21\nNotice...\nIgnored 1 1 1 1 1 1 1");
    let Some(ProductArtifact::Rainfall(r)) = product.parsed else {
        panic!("expected precipitation totals")
    };
    assert_eq!(r.hours, [1, 3, 6, 12, 24, 48, 72]);
    assert_eq!(r.stations.len(), 2);
    assert_eq!(r.stations[0].station, "Nooksack River");
    assert_eq!(r.stations[1].station, "Abernathy RAWS");
    assert_eq!(r.stations[0].totals[0], None);
    assert_eq!(
        r.stations[0].totals[1],
        Some(emwin_parser::RainfallAmount::Measured(0.))
    );
    assert_eq!(
        r.stations[1].totals[3],
        Some(emwin_parser::RainfallAmount::Trace)
    );
    assert_eq!(product.issues[0].code, "invalid_rainfall_row");
}

#[test]
fn invalid_creation_clock_does_not_silently_date_a_series() {
    let product = emwin_parser::enrich_product_at(
        "FTPCAR.TXT",
        b"FOUS81 KCAR 280644\nFTPCAR\n.E MEZ001 0705 Z DH21/DC2207062560/TAIFZZZ/DIH3/71/63",
        "2026-12-28T06:44:00Z".parse().unwrap(),
    );
    assert_eq!(product.issues.len(), 1);
    assert_eq!(product.issues[0].code, "invalid_shef_creation_time");
    let rows = &product
        .parsed
        .as_ref()
        .unwrap()
        .as_shef()
        .unwrap()
        .observations;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].creation_control.as_deref(), Some("DC2207062560"));
    assert_eq!(
        rows[0].observed_at.as_deref(),
        Some("2026-07-05T21:00:00+00:00")
    );
}

#[test]
fn creation_control_forms_are_checked_across_statements() {
    let product=emwin_parser::enrich_product_at("RRMSEW.TXT",b"SRUS46 KSEW 280513\nRRMSEW\n.A STN 1228 Z DH06/DC1228/HG 1\n.A STN 1228 Z DH06/DC122805/HG 2\n.E STN 220705 Z DH21/DC07060229/HG/DIH3/3\n.E STN 0705 Z DH21/DC2207062400/HG/DIH3/4", "2026-12-28T06:44:00Z".parse().unwrap());
    assert_eq!(product.issues.len(), 1, "{:?}", product.issues);
    assert_eq!(product.issues[0].code, "shef_creation_date_mismatch");
    let rows = &product
        .parsed
        .as_ref()
        .unwrap()
        .as_shef()
        .unwrap()
        .observations;
    for row in &rows[2..4] {
        assert_eq!(
            row.observed_at.as_deref(),
            Some("2022-07-05T21:00:00+00:00")
        );
    }
    for block in [
        ".A STN 1228 Z DH06/DC12282401/HG 1\n.A STN 1228 Z DH06/DC12282401/HG 2",
        ".B TOP 1228 Z DH06/DC122825/HG\nSTN 1\n.END",
        ".B TOP 1228 Z DH06/HG\nSTN DC2207062560 1\n.END",
    ] {
        let bad = common::inline(
            "RRMSEW.TXT",
            format!("SRUS46 KSEW 280513\nRRMSEW\n{block}").as_bytes(),
        );
        assert_eq!(bad.issues.len(), 1, "{:?}", bad.issues);
        assert_eq!(bad.issues[0].code, "invalid_shef_creation_time");
    }
}

#[test]
fn station_creation_anchor_precedes_date_overrides() {
    let p=emwin_parser::enrich_product_at("RRMSEW.TXT",b"SRUS46 KSEW 280513\nRRMSEW\n.B TOP 0705 Z DH06/HG\nSTA DD28/DC2207060229 5.0\nSTB DM0705/DC2207060229 6.0\n.END","2026-12-28T05:13:00Z".parse().unwrap());
    let rows = &p.parsed.as_ref().unwrap().as_shef().unwrap().observations;
    assert_eq!(
        rows[0].observed_at.as_deref(),
        Some("2022-07-28T06:00:00+00:00")
    );
    assert_eq!(
        rows[1].observed_at.as_deref(),
        Some("2022-07-05T06:00:00+00:00")
    );
}
#[test]
fn stale_ftp_series_is_not_dated_as_current() {
    let product=emwin_parser::enrich_product_at("FTPCAR.TXT",b"FOUS81 KCAR 280644\nFTPCAR\n.E MEZ001 0705 Z DH21/DC2207060229/TAIFZZZ/DIH3/\n.E1 71/63\n.E MEZ002 0705 Z DH21/DC2207060229/TAIFZZZ/DIH3/52","2026-12-28T06:44:00Z".parse().unwrap());
    assert_eq!(product.issues.len(), 1);
    assert_eq!(product.issues[0].code, "shef_creation_date_mismatch");
    let rows = &product
        .parsed
        .as_ref()
        .unwrap()
        .as_shef()
        .unwrap()
        .observations;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].creation_control.as_deref(), Some("DC2207060229"));
    assert_eq!(
        rows[1].observed_at.as_deref(),
        Some("2022-07-06T00:00:00+00:00")
    );
    let revised=common::inline("RRMTUA.TXT",b"SRUS44 KTUA 280553\nRRMTUA\n.ER THCO2 20261228 Z DH06/DC12280552/HGIFZ/DIH1\n.E1 4.52 / 4.52 /\n.E1 4.51");
    assert!(revised.issues.is_empty());
    assert_eq!(
        revised.parsed.unwrap().as_shef().unwrap().observations[2]
            .observed_at
            .as_deref(),
        Some("2026-12-28T08:00:00+00:00")
    );
}

#[test]
fn revised_series_preserves_station_clock_and_revision() {
    let p=common::inline("RRMDVN.TXT",b"SRUS43 KDVN 280222\nRRMDVN\n.ER BLVI4 20261227 Z DC202612280222/DUE/DQG/DH18/HTIFE/DIH6/\n.E1 4.9/4.8\n.E2 4.7\n.er DLDI4 20261227 Z DH18/HTIFE/DIH6/5.1");
    assert!(p.issues.is_empty(), "{:?}", p.issues);
    let rows = &p.parsed.as_ref().unwrap().as_shef().unwrap().observations;
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r.format == ShefFormat::Er));
    assert_eq!(rows[0].station, "BLVI4");
    assert_eq!(
        rows[1].observed_at.as_deref(),
        Some("2026-12-28T00:00:00+00:00")
    );
    assert_eq!(rows[2].raw, ".E2 4.7");
    assert_eq!(rows[2].qualifier.as_deref(), Some("G"));
    assert_eq!(rows[3].station, "DLDI4");
    assert_eq!(rows[3].observed_at, rows[0].observed_at);
}

#[test]
fn headwater_thresholds_and_stage_guidance_are_not_narrative() {
    let p=common::inline("FFHPA2.TXT",b"FOUS71 KRHA 280150\nFFHPA2\n.B RHA 261228 Z DH00/DC2612280130/DUE/PPHCF/PPTCF/PPQCF/PPKCF\nARHP1 2.0/2.0/2.2/2.8 :Archbald\n.END\n.E ARHP1 20261228 DC2612280150/DH03/HGIFX/DIH3/\n.E1 4.1/3.9");
    assert!(p.issues.is_empty(), "{:?}", p.issues);
    let rows = &p.parsed.as_ref().unwrap().as_shef().unwrap().observations;
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[3].parameter, "PPKCF");
    assert_eq!(rows[3].value, ShefValue::Measured { value: 2.8 });
    assert_eq!(rows[5].parameter, "HGIFX");
    assert_eq!(
        rows[5].observed_at.as_deref(),
        Some("2026-12-28T06:00:00+00:00")
    );
    let narrative = common::inline(
        "FFHPA2.TXT",
        b"FOUS71 KRHA 280150\nFFHPA2\n.EXTENDED OUTLOOK...",
    );
    assert_eq!(narrative.family, Some("nws_text_product"));
    assert!(narrative.issues.is_empty() && narrative.parsed.is_none());

    let revised = common::inline(
        "FFHPA2.TXT",
        b"FOUS71 KRHA 280150\nFFHPA2\n.ER ARHP1 20261228 Z DH03/HGIFX/DIH3/4.1",
    );
    let series = revised.parsed.as_ref().unwrap().as_shef().unwrap();
    assert_eq!(series.observations[0].format, ShefFormat::Er);
    assert_eq!(
        series.observations[0].value,
        ShefValue::Measured { value: 4.1 }
    );
}

#[test]
fn river_report_preserves_revisions_wind_and_missing_values() {
    let p = common::inline("RR3ACR.TXT", b"SRAK58 PACR 271915\nRR3ACR\n.AR AYSA2 20261227 Z DH1700/DC202612271700/TAIRZ 17/\n.A CCSA2 20261227 DH1900/DC2612271915/QRIRZZ -9999 :ICE\n.A JREA2 20261227 Z DH1900/US 4/UD 267/UP 5/\n");
    assert!(p.issues.is_empty(), "{:?}", p.issues);
    let obs = &p
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_shef)
        .expect("RR3 observations")
        .observations;
    assert_eq!(obs.len(), 5);
    assert!(obs[0].raw.starts_with(".AR "));
    assert_eq!(obs[0].format, ShefFormat::Ar);
    assert_eq!(
        obs[0].observed_at.as_deref(),
        Some("2026-12-27T17:00:00+00:00")
    );
    assert_eq!(obs[1].value, ShefValue::Missing);
    assert_eq!(obs[3].parameter, "UD");
    assert_eq!(obs[3].value, ShefValue::Measured { value: 267. });
}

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
        if case.name == "RRAHFO.TXT" {
            assert!(
                enrichment.issues.is_empty(),
                "{}: outage notice is not a bad measurement",
                case.name
            );
            let observations = &bulletin.observations;
            assert_eq!(
                observations.len(),
                198 * 4,
                "{}: four durations per reporting station",
                case.name
            );
            assert!(
                observations
                    .iter()
                    .all(|o| !matches!(o.station.as_str(), "HNL" | "HJR"))
            );
            assert_eq!(
                observations
                    .iter()
                    .filter(|o| o.value == ShefValue::Missing)
                    .count(),
                37
            );
            assert_eq!(
                observations
                    .iter()
                    .filter(|o| o.value == ShefValue::Measured { value: 0.0 })
                    .count(),
                496
            );
            assert_eq!(observations[0].station, "MKAH1");
            assert_eq!(observations[3].parameter, "PPD");
            assert_eq!(observations[3].value, ShefValue::Measured { value: 0.07 });
            assert_eq!(observations[791].station, "PLAH1");
            assert_eq!(observations[791].value, ShefValue::Measured { value: 0.02 });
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
    let enrichment = common::inline("RRMSEW.TXT", body);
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
