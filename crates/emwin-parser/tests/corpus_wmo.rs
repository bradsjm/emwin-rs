//! WMO enrichment must preserve reports, their order, and each group's conditions.
//! Valid reports alone cannot detect lost diagnostics when a damaged first station is skipped.
//! Clean headers cannot expose report markers in remarks that change the next station's kind.
//! Routing checks alone miss damaged winds, leading text that hides explicit reports, and
//! remark pressures mistaken for visibility in an otherwise wind-only change group.

mod common;

use common::{
    assert_family, assert_supported_family, assert_wmo, enrich, fixture_cases, issue_codes,
};
use emwin_parser::{MetarReportKind, ProductArtifact, TafForecastGroupKind, enrich_product};

#[test]
fn aviation_metar_survives_damaged_wind() {
    let result = enrich_product(
        "SAUS70.TXT",
        b"SAUS70 KWBC 200400\nMETAR KMWN 200350Z 12\xff05KT 10SM CLR=",
    );
    let reports = &result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_metar)
        .expect("METAR")
        .reports;
    assert_eq!(reports[0].station, "KMWN");
    assert!(reports[0].wind.is_none());
    assert_eq!(reports[0].visibility.as_deref(), Some("10SM"));
}

#[test]
fn aviation_taf_survives_damaged_wind_and_shear() {
    for wind in ["12�05KT", "WS020/12�KT"] {
        let text = format!("FTUS42 KGSP 140501\nTAFHKY\nTAF KHKY 140501Z 1405/1424 {wind} P6SM=");
        let result = enrich_product("TAFHKY.txt", text.as_bytes());
        let taf = result
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_taf)
            .expect("TAF");
        assert_eq!(taf.station, "KHKY");
        assert!(taf.initial_conditions.wind.is_none());
        assert!(taf.initial_conditions.wind_shear.is_none());
        assert_eq!(taf.initial_conditions.visibility.as_deref(), Some("P6SM"));
    }
}

#[test]
fn aviation_mixed_collective_preserves_first_report() {
    for (first, kind) in [
        ("", MetarReportKind::Metar),
        ("SPECI ", MetarReportKind::Speci),
        ("001\nSPECI ", MetarReportKind::Speci),
    ] {
        let text = format!(
            "SAUS70 KWBC 200400\nMETAR\n\n{first}KMWN 200350Z 31037G65KT 0000=\nSPECI KDSM 200355Z 33007KT 10SM CLR="
        );
        let result = enrich_product("SAUS70.TXT", text.as_bytes());
        let reports = &result
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_metar)
            .expect("collective")
            .reports;
        assert_eq!(
            reports
                .iter()
                .map(|r| (r.station.as_str(), r.kind))
                .collect::<Vec<_>>(),
            [("KMWN", kind), ("KDSM", MetarReportKind::Speci)]
        );
    }
}

#[test]
fn aviation_collective_reports_invalid_first_station_and_keeps_next() {
    for report in [
        "KMWN BADTIME",
        "COR KMWN BADTIME",
        "KMWN COR BADTIME",
        "COR BAD 200350Z",
        "BAD 200350Z",
    ] {
        let text = format!("SAUS70 KWBC 200400\nMETAR\n{report}=KDSM 200355Z 33007KT 10SM CLR=");
        let result = enrich_product("SAUS70.TXT", text.as_bytes());
        let reports = &result
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_metar)
            .expect("collective")
            .reports;
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].station, "KDSM");
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].code, "invalid_metar_report");
        assert_eq!(result.issues[0].line, Some(format!("METAR {report}")));
    }
}

#[test]
fn aviation_collective_ignores_report_markers_in_remarks() {
    for (separator, remarks) in [
        (" 10SM ", "NO SPECI"),
        ("", "NO SPECI"),
        (" ", "SPECI KABC 200353Z 2SM"),
        ("", "SPECI KABC 200353Z 2SM"),
        (" ", "NO COR"),
    ] {
        let text = format!(
            "SAUS70 KWBC 200400\nMETAR\nKMWN 200350Z{separator}RMK {remarks}=KDSM 200355Z 10SM CLR="
        );
        let result = enrich_product("SAUS70.TXT", text.as_bytes());
        let reports = &result
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_metar)
            .expect("collective")
            .reports;
        assert_eq!(
            reports
                .iter()
                .map(|report| (report.station.as_str(), report.kind))
                .collect::<Vec<_>>(),
            [
                ("KMWN", MetarReportKind::Metar),
                ("KDSM", MetarReportKind::Metar)
            ]
        );
        assert_eq!(reports[0].remarks.as_deref(), Some(remarks));
    }
}

#[test]
fn aviation_metar_keeps_whole_miles() {
    let result = enrich_product(
        "SAUS70.TXT",
        b"SAUS70 KWBC 200400\nMETAR KMWN 200350Z 31037KT 1 1/2SM BR=",
    );
    let reports = &result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_metar)
        .expect("METAR")
        .reports;
    assert_eq!(reports[0].visibility.as_deref(), Some("1 1/2SM"));
}

#[test]
fn aviation_taf_preserves_visibility_by_group() {
    let result = enrich_product(
        "TAFHKY.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAFHKY.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("KHKY");
    assert_eq!(taf.groups[1].valid_from.as_deref(), Some("140700"));
    assert_eq!(
        taf.groups[1].conditions.visibility.as_deref(),
        Some("1 1/2SM")
    );

    let result = enrich_product(
        "TAFMD3.TXT",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAFMD3.TXT"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("YWLM");
    assert_eq!(
        taf.groups
            .iter()
            .map(|g| g.conditions.visibility.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("9999"),
            Some("9999"),
            Some("9999"),
            Some("3000"),
            Some("3000"),
            Some("1000")
        ]
    );

    let result = enrich_product(
        "TAFMD3.TXT",
        b"FTXX99 KWBC 172036\nTAF\nTAF YWLM 172013Z 1721/1818 17006KT 9999 \
          BECMG 1802/1803 15012KT RMK T 24 25 27 26 Q 1012 1011 1010 1011=",
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("YWLM");
    assert_eq!(taf.initial_conditions.visibility.as_deref(), Some("9999"));
    assert_eq!(taf.groups.len(), 1);
    let change = &taf.groups[0];
    assert_eq!(change.change_kind, TafForecastGroupKind::Becmg);
    assert_eq!(change.conditions.wind.as_ref().expect("wind").speed_kt, 12);
    assert_eq!(change.conditions.visibility, None);
}

#[test]
fn metar_corpus_routes_to_wmo_bulletins() {
    for case in fixture_cases("wmo", "metar_collective") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "metar_collective",
            &case,
            &["invalid_metar_bulletin", "invalid_metar_report"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_metar()
            .unwrap_or_else(|| panic!("{} -> expected METAR artifact", case.name));
        assert!(
            !bulletin.reports.is_empty(),
            "{} -> expected METAR reports",
            case.name
        );
        for report in &bulletin.reports {
            assert!(
                !report.station.trim().is_empty(),
                "{} -> expected METAR station",
                case.name
            );
            assert!(
                !report.observation_time.trim().is_empty(),
                "{} -> expected METAR observation time",
                case.name
            );
            assert!(
                !report.raw.trim().is_empty(),
                "{} -> expected preserved METAR report text",
                case.name
            );
            if let Some(wind) = &report.wind
                && let Some(gust_kt) = wind.gust_kt
            {
                assert!(
                    gust_kt >= wind.speed_kt,
                    "{} -> METAR gust must be at least steady wind",
                    case.name
                );
            }
            if let Some(altimeter) = &report.altimeter {
                assert!(
                    !altimeter.trim().is_empty(),
                    "{} -> expected non-empty METAR altimeter token",
                    case.name
                );
            }
        }
    }
}

#[test]
fn taf_corpus_routes_to_wmo_bulletins() {
    for case in fixture_cases("wmo", "taf_bulletin") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "taf_bulletin",
            &case,
            &["invalid_taf_bulletin"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_taf()
            .unwrap_or_else(|| panic!("{} -> expected TAF artifact", case.name));
        assert!(
            !bulletin.station.trim().is_empty(),
            "{} -> expected station",
            case.name
        );
        assert!(
            !bulletin.issue_time.trim().is_empty(),
            "{} -> expected TAF issue time",
            case.name
        );
        assert!(
            !bulletin.raw.trim().is_empty(),
            "{} -> expected preserved TAF text",
            case.name
        );
        assert_eq!(
            bulletin.valid_from.is_some(),
            bulletin.valid_to.is_some(),
            "{} -> TAF validity bounds must be paired",
            case.name
        );
        for group in &bulletin.groups {
            assert!(
                !group.raw.trim().is_empty(),
                "{} -> expected TAF group raw text",
                case.name
            );
            if let Some(probability_percent) = group.probability_percent {
                assert!(
                    matches!(
                        group.change_kind,
                        TafForecastGroupKind::Prob
                            | TafForecastGroupKind::Tempo
                            | TafForecastGroupKind::Inter
                    ),
                    "{} -> only PROB, TEMPO, or INTER groups may carry probability",
                    case.name
                );
                assert!(
                    probability_percent <= 100,
                    "{} -> invalid TAF probability",
                    case.name
                );
            }
        }
    }
}

#[test]
fn sigmet_corpus_routes_to_wmo_bulletins() {
    for case in fixture_cases("wmo", "sigmet_bulletin") {
        let enrichment = enrich(&case);
        if enrichment.family == Some("international_sigmet_bulletin") {
            assert!(
                issue_codes(&enrichment.issues)
                    .contains("unsupported_international_sigmet_bulletin"),
                "{} -> expected unsupported international SIGMET issue",
                case.name
            );
            continue;
        }
        assert_supported_family(
            &enrichment,
            "sigmet_bulletin",
            &case,
            &["invalid_sigmet_bulletin"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_sigmet()
            .unwrap_or_else(|| panic!("{} -> expected SIGMET artifact", case.name));
        assert!(
            !bulletin.sections.is_empty(),
            "{} -> expected SIGMET sections",
            case.name
        );
        assert!(
            bulletin
                .sections
                .iter()
                .any(|section| !section.raw.trim().is_empty()),
            "{} -> expected populated SIGMET sections",
            case.name
        );
    }
}

#[test]
fn fd_corpus_routes_to_wmo_bulletins() {
    for case in fixture_cases("wmo", "fd_bulletin") {
        let enrichment = enrich(&case);
        assert_supported_family(
            &enrichment,
            "fd_bulletin",
            &case,
            &["invalid_fd_bulletin", "missing_reference_time"],
        );
        let Some(artifact) = enrichment.parsed.as_ref() else {
            continue;
        };
        let bulletin = artifact
            .as_fd()
            .unwrap_or_else(|| panic!("{} -> expected FD artifact", case.name));
        assert!(
            !bulletin.forecasts.is_empty(),
            "{} -> expected FD forecasts",
            case.name
        );
        assert!(
            !bulletin.based_on_time.trim().is_empty(),
            "{} -> expected FD based-on time",
            case.name
        );
        assert!(
            !bulletin.valid_time.trim().is_empty(),
            "{} -> expected FD valid time",
            case.name
        );
        assert!(
            !bulletin.levels.is_empty(),
            "{} -> expected FD levels",
            case.name
        );
        for forecast in &bulletin.forecasts {
            assert!(
                !forecast.station.trim().is_empty(),
                "{} -> expected FD station",
                case.name
            );
            assert!(
                !forecast.groups.is_empty(),
                "{} -> expected FD forecast groups",
                case.name
            );
            for group in &forecast.groups {
                assert!(
                    group.altitude_hundreds_ft > 0,
                    "{} -> expected positive FD altitude",
                    case.name
                );
                if group.wind_direction_degrees.is_some() {
                    assert!(
                        group.wind_speed_kt.is_some(),
                        "{} -> FD wind direction requires speed",
                        case.name
                    );
                }
            }
        }
    }
}

#[test]
fn dcp_corpus_routes_to_wmo_bulletins() {
    for case in fixture_cases("wmo", "dcp_telemetry_bulletin") {
        let filename = if case.name == "SXMS50.TXT" {
            "MISDCPSV.TXT"
        } else {
            &case.name
        };
        let enrichment = enrich_product(filename, &case.bytes);
        let artifact = assert_wmo(&enrichment, "dcp_telemetry_bulletin", &case, &[]);
        let bulletin = artifact
            .as_dcp()
            .unwrap_or_else(|| panic!("{} -> expected DCP artifact", case.name));
        assert!(
            bulletin.platform_id.is_some() || !bulletin.lines.is_empty(),
            "{} -> expected DCP payload",
            case.name
        );
    }
}

fn assert_explicit_unsupported_family(family: &str, issue_code: &str, title: &str) {
    for case in fixture_cases("wmo", family) {
        let enrichment = enrich(&case);
        assert_family(&enrichment, family, &case);
        assert_eq!(
            enrichment.title,
            Some(title),
            "{} -> expected title {title}, got {:?}",
            case.name,
            enrichment.title
        );
        assert!(
            enrichment.parsed.is_none(),
            "{} -> expected no parsed artifact",
            case.name
        );
        assert!(
            issue_codes(&enrichment.issues).contains(issue_code),
            "{} -> expected issue code {issue_code}, got {:?}",
            case.name,
            issue_codes(&enrichment.issues)
        );
    }
}

#[test]
fn canadian_tornado_warning_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_tornado_warning_bulletin",
        "unsupported_canadian_tornado_warning_bulletin",
        "Canadian tornado warning bulletin",
    );
}

#[test]
fn canadian_severe_thunderstorm_warning_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_severe_thunderstorm_warning_bulletin",
        "unsupported_canadian_severe_thunderstorm_warning_bulletin",
        "Canadian severe thunderstorm warning bulletin",
    );
}

#[test]
fn canadian_tropical_cyclone_public_information_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_tropical_cyclone_public_information",
        "unsupported_canadian_tropical_cyclone_public_information",
        "Canadian tropical cyclone public information",
    );
}

#[test]
fn canadian_tropical_cyclone_watch_warning_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_tropical_cyclone_watch_warning_bulletin",
        "unsupported_canadian_tropical_cyclone_watch_warning_bulletin",
        "Canadian tropical cyclone watch/warning bulletin",
    );
}

#[test]
fn canadian_tropical_cyclone_technical_discussion_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_tropical_cyclone_technical_discussion",
        "unsupported_canadian_tropical_cyclone_technical_discussion",
        "Canadian tropical cyclone technical discussion",
    );
}

#[test]
fn canadian_storm_summary_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_storm_summary",
        "unsupported_canadian_storm_summary",
        "Canadian storm summary",
    );
}

#[test]
fn canadian_special_weather_statement_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_special_weather_statement",
        "unsupported_canadian_special_weather_statement",
        "Canadian special weather statement",
    );
}

#[test]
fn canadian_volcanic_ash_corpus_routes_to_explicit_unsupported_family() {
    assert_explicit_unsupported_family(
        "canadian_volcanic_ash_bulletin",
        "unsupported_canadian_volcanic_ash_bulletin",
        "Canadian volcanic ash bulletin",
    );
}
