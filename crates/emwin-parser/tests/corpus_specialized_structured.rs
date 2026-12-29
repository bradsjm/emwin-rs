//! Structured bulletins must retain every station and the outer header.
//! Ordinary corpus routing checks do not catch a repeated envelope swallowing the first DSM row.

mod common;

use common::{assert_specialized, assert_supported_family, enrich, fixture_cases};
use emwin_parser::SpcOutlookFormat;

#[test]
fn numeric_month_and_sparse_rows_keep_their_column_positions() {
    let sea = emwin_parser::enrich_product(
        "CF6SEA.TXT",
        include_bytes!("fixtures/products/specialized/cf6/CF6-CF6SEA.txt"),
    );
    assert_eq!(sea.parsed.as_ref().unwrap().as_cf6().unwrap().month, 2);
    let wys = emwin_parser::enrich_product(
        "CF6WYS.TXT",
        include_bytes!("fixtures/products/specialized/cf6/CF6-CF6WYS.txt"),
    );
    let bulletin = wys.parsed.as_ref().unwrap().as_cf6().unwrap();
    assert_eq!(bulletin.rows.len(), 24);
    let day = &bulletin.rows[23];
    assert_eq!((day.day, day.avg_wind_mph), (24, Some(0.)));
    assert!(day.max_temp_f.is_none() && day.weather_codes.is_none());
}

#[test]
fn cf6_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "cf6") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "cf6_bulletin",
            &case,
            &["invalid_cf6_bulletin"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_cf6()
            .unwrap_or_else(|| panic!("{} -> expected CF6 artifact", case.name));
        assert!(
            !bulletin.station.trim().is_empty(),
            "{} -> expected station",
            case.name
        );
        assert!(
            (1..=12).contains(&bulletin.month),
            "{} -> expected month",
            case.name
        );
        assert!(
            !bulletin.rows.is_empty(),
            "{} -> expected day rows",
            case.name
        );
    }
}

#[test]
fn nested_daily_summary_keeps_outer_identity() {
    let decode = |header: &str, hours: usize| {
        let text = format!(
            "219\nCXUS44 KFWD 280020\nDSMCNW\n{header}\nKCNW DS 19/01 M/M//M/M//M/00{}",
            "/M".repeat(hours)
        );
        emwin_parser::enrich_product_at(
            "DSMCNW.TXT",
            text.as_bytes(),
            "2026-12-28T00:20:00Z".parse().unwrap(),
        )
    };
    let header = "CXUS44 KFWD 200620\nDSMCNW";
    let product = decode(header, 27);
    assert!(product.issues.is_empty(), "{:?}", product.issues);
    let envelope = product.header.unwrap();
    assert_eq!(envelope.ddhhmm, "280020");
    assert_eq!(envelope.afos, "DSMCNW");
    let report = &product.parsed.as_ref().unwrap().as_dsm().unwrap().summaries[0];
    assert_eq!(report.station, "KCNW");
    assert_eq!(report.date, "2026-01-19");
    assert_eq!(report.max_temp_f, None);
    assert_eq!(report.precip_day_inches, Some(0.));
    assert_eq!(report.hourly_precip_inches, vec![None; 24]);
    assert!(decode(header, 23).parsed.is_none());
    for bad in [
        "CXUS44 KFWD 200620\nDSMXXX",
        "CXUS44 KBOX 200620\nDSMCNW",
        "CXUS45 KFWD 200620\nDSMCNW",
    ] {
        assert!(decode(bad, 27).parsed.is_none());
    }
}

#[test]
fn repeated_wmo_daily_header_keeps_first_station_without_afos() {
    let text = include_str!("fixtures/products/specialized/dsm/DSM-DSM.txt");
    let first = "CDUS27 KZME 270616";
    let nested = text.replacen(first, "CDUS27 KZME 270621\nCDUS27 KZME 270616", 1);
    let product = emwin_parser::enrich_product("DSM.TXT", nested.as_bytes());
    assert_eq!(product.wmo_header.unwrap().ddhhmm, "270621");
    assert!(product.header.is_none());
    assert_eq!(
        product.parsed.unwrap().as_dsm().unwrap().summaries[0].station,
        "KHKS"
    );
    let mismatched = nested.replace(first, "CDUS27 KBOX 270616");
    let product = emwin_parser::enrich_product("DSM.TXT", mismatched.as_bytes());
    assert!(
        product
            .issues
            .iter()
            .any(|i| i.code == "invalid_dsm_summary")
    );
    assert_eq!(
        product.parsed.unwrap().as_dsm().unwrap().summaries[0].station,
        "KFSM"
    );
}

#[test]
fn dsm_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "dsm") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "dsm_bulletin",
            &case,
            &["invalid_dsm_bulletin"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_dsm()
            .unwrap_or_else(|| panic!("{} -> expected DSM artifact", case.name));
        assert!(
            !bulletin.summaries.is_empty(),
            "{} -> expected DSM summaries",
            case.name
        );
        for summary in &bulletin.summaries {
            assert!(
                !summary.station.trim().is_empty(),
                "{} -> expected DSM station",
                case.name
            );
            assert!(
                !summary.date.trim().is_empty(),
                "{} -> expected DSM date",
                case.name
            );
            assert_eq!(
                summary.hourly_precip_inches.len(),
                24,
                "{} -> expected 24 hourly precipitation values",
                case.name
            );
            if summary.max_wind_time.is_some() {
                assert!(
                    summary.max_wind_mph.is_some(),
                    "{} -> DSM max wind time requires max wind speed",
                    case.name
                );
            }
            if summary.max_gust_time.is_some() {
                assert!(
                    summary.max_gust_mph.is_some(),
                    "{} -> DSM max gust time requires max gust speed",
                    case.name
                );
            }
            if summary.max_wind_dir_degrees.is_some() {
                assert!(
                    summary.max_wind_mph.is_some(),
                    "{} -> DSM max wind direction requires max wind speed",
                    case.name
                );
            }
        }
    }
}

#[test]
fn hml_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "hml") {
        let enrichment = enrich(&case);
        let artifact = assert_specialized(&enrichment, "hml_bulletin", &case, &[]);
        let bulletin = artifact
            .as_hml()
            .unwrap_or_else(|| panic!("{} -> expected HML artifact", case.name));
        assert!(
            !bulletin.documents.is_empty(),
            "{} -> expected HML documents",
            case.name
        );
    }
}

#[test]
fn ero_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "ero") {
        let enrichment = enrich(&case);
        let artifact = assert_specialized(&enrichment, "ero_bulletin", &case, &[]);
        let bulletin = artifact
            .as_ero()
            .unwrap_or_else(|| panic!("{} -> expected ERO artifact", case.name));
        assert!(
            !bulletin.outlooks.is_empty(),
            "{} -> expected ERO outlooks",
            case.name
        );
    }
}

#[test]
fn spc_outlook_corpus_routes_to_structured_bulletins() {
    for case in fixture_cases("specialized", "spc_outlook") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "spc_outlook_bulletin",
            &case,
            &["invalid_spc_outlook_bulletin"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_spc_outlook()
            .unwrap_or_else(|| panic!("{} -> expected SPC outlook artifact", case.name));
        assert!(
            !bulletin.days.is_empty(),
            "{} -> expected SPC days",
            case.name
        );
        match bulletin.format {
            SpcOutlookFormat::Points => assert!(
                bulletin.days.iter().all(|day| !day.outlooks.is_empty()),
                "{} -> expected day outlooks",
                case.name
            ),
            SpcOutlookFormat::ArealOutline => {}
        }
    }
}
