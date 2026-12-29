//! Protect KNHC mission routing, numeric units, missing fields and the UTC rollover.
//! Treating RECCO as HDOB or losing a valid neighbor can still yield a recognizable WMO header.
//! The generic WMO corpus does not assert aircraft samples, quality flags or row diagnostics.

use emwin_parser::{
    ExtractionMetrics, ExtractionOutcome, HurricaneRecon, detail_product_v2, enrich_product,
};

const RECCO: &str = "URNT10 KNHC 272116\n97779 21154 10344 75400 91500 23086 91//3 /6933\nRMK AF303 02WSA TRACK65 OB 05\nDEW POINT NEG 63 DEGREES C\n;";
const HDOB: &str = "URNT15 KNHC 272157\nAF303 02WSA TRACK65 HDOB 22 20261227\n214830 3454N 07233W 3004 09363 0212 -425 -442 233067 068 /// /// 03\n$$\n;";

#[test]
fn recco_retains_the_coded_dewpoint_gap_and_mission_remarks() {
    let p = enrich_product("RECCO.TXT", RECCO.as_bytes());
    assert_eq!(p.extraction_quality().outcome, ExtractionOutcome::Parsed);
    assert!(p.pil.is_none());
    let HurricaneRecon::Recco {
        observation: r,
        remarks,
        ..
    } = p.parsed.as_ref().unwrap().as_hurricane_recon().unwrap()
    else {
        panic!("expected RECCO")
    };
    assert_eq!((r.latitude, r.longitude), (34.4, -75.4));
    assert_eq!(
        (r.wind_direction_degrees, r.wind_speed_kt),
        (Some(230), Some(86))
    );
    assert_eq!(
        (r.pressure_altitude_m, r.temperature_c, r.dewpoint_c),
        (Some(9150), Some(-41), None)
    );
    assert!(remarks.as_deref().unwrap().contains("DEW POINT NEG 63"));
    assert_eq!(r.time_utc, "21:15");
}

#[test]
fn variable_recco_wind_keeps_speed_and_optional_groups() {
    let p = enrich_product(
        "R.TXT",
        b"URNT10 KNHC 272116\n97779 20430 30303 87900 05000 99005 17//1 /9846 41840\n;",
    );
    let HurricaneRecon::Recco {
        observation: r,
        optional_groups,
        ..
    } = p
        .parsed
        .as_ref()
        .expect("valid RECCO")
        .as_hurricane_recon()
        .unwrap()
    else {
        panic!("expected RECCO")
    };
    assert_eq!((r.wind_direction_degrees, r.wind_speed_kt), (None, Some(5)));
    assert_eq!(optional_groups, &["41840"]);
}

#[test]
fn high_altitude_pressure_departure_is_not_surface_pressure() {
    let p = enrich_product("HDOB.TXT", HDOB.as_bytes());
    assert_eq!(p.extraction_quality().outcome, ExtractionOutcome::Parsed);
    let v = serde_json::to_value(detail_product_v2(&p)).unwrap();
    assert_eq!(v["artifact"]["kind"], "hurricane_recon");
    let row = &v["artifact"]["data"]["observations"][0];
    assert_eq!(row["observed_at"], "2026-12-27T21:48:30+00:00");
    assert_eq!(row["pressure_mb"], 300.4);
    assert_eq!(row["d_value_m"], 212);
    assert_eq!(row["quality_flags"], "03");
    assert_eq!(row["longitude"], -72.55);
    assert!(row["surface_pressure_mb"].is_null() && row["surface_wind_kt"].is_null());
    assert!(row.get("raw").is_none());
}

#[test]
fn partial_hdob_separates_issue_counts_from_product_counts() {
    let p=enrich_product("HDOB.TXT",b"URNT15 KNHC 010001\nAF302 1712A KATRINA HDOB 41 20050930\n235930 2612N 08752W 7010 03057 9282 +102 +102 141153 166 148 999 00\ntruncated\n000000 2660N 08752W 7010 03057 9282 +102 +102 141153 166 148 999 00\n000030 2612N 08752W 0010 00010 0012 //// //// 999999 999 999 999 00\n$$");
    let HurricaneRecon::Hdob {
        observations: rows, ..
    } = p.parsed.as_ref().unwrap().as_hurricane_recon().unwrap()
    else {
        panic!("expected HDOB")
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].surface_pressure_mb, Some(928.2));
    assert_eq!(
        (
            rows[0].wind_speed_kt,
            rows[0].surface_wind_kt,
            rows[0].rain_rate_mm_h
        ),
        (Some(153), Some(148), None)
    );
    assert_eq!(rows[1].observed_at, "2005-10-01T00:00:30+00:00");
    assert_eq!(rows[1].pressure_mb, Some(1001.0));
    assert_eq!(rows[1].wind_speed_kt, None);
    assert_eq!(p.issues.len(), 2);
    assert!(
        p.issues
            .iter()
            .all(|i| i.code == "invalid_hdob_observation")
    );
    let mut metrics = ExtractionMetrics::default();
    metrics.record(&p.extraction_quality());
    assert_eq!(metrics.totals.partial, 1);
    assert_eq!(metrics.totals.products_with_issues_total, 1);
    assert_eq!(metrics.families["hurricane_recon_bulletin"].issues_total, 2);
}

#[test]
fn exact_routing_and_malformed_recon_are_distinct() {
    for text in [RECCO, HDOB] {
        for center in ["KWBC", "KBIX"] {
            let relay = text.replace("KNHC", center);
            assert_eq!(
                enrich_product("R.TXT", relay.as_bytes()).parsed,
                enrich_product("R.TXT", text.as_bytes()).parsed
            );
        }
    }
    for text in [
        RECCO.replace("KNHC", "KZZZ"),
        HDOB.replace("URNT15", "URNT13"),
    ] {
        let p = enrich_product("R.TXT", text.as_bytes());
        assert_ne!(p.family, Some("hurricane_recon_bulletin"));
    }
    for text in [
        RECCO.replace("10344", "14344"),
        RECCO.replace("23086", "37086"),
        HDOB.replace("3454N", "3460N"),
        HDOB.replace("HDOB", "XXXX"),
        "URNT10 KNHC 272116\nBAD REPORT".into(),
    ] {
        let p = enrich_product("R.TXT", text.as_bytes());
        assert_eq!(
            p.extraction_quality().outcome,
            ExtractionOutcome::Malformed,
            "{p:?}"
        );
        assert_eq!(p.issues[0].code, "invalid_hurricane_recon_bulletin");
    }
}
