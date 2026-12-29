use super::{ClassificationCandidate, NormalizedInput, ParsedEnvelope, classify};

#[test]
fn communications_grammar_requires_an_explicit_test_and_origin() {
    for (message, expected) in [
        (
            "NTXX98 PHEB 271300\nPTWC  PRIMARY-SIDE TEST FROM SITE9",
            true,
        ),
        ("NTXX98 PHEB 271300\nPTWC  PRIMARY-SIDE TEST FROM", false),
        (
            "NTXX98 PHEB 271300\nPTWC  PRIMARY-SIDE TEST FROM SITE9 CANCELLED",
            false,
        ),
        (
            "NTXX98 PHFO 271300\nPTWC  PRIMARY-SIDE TEST FROM SITE9",
            false,
        ),
        (
            "WOUS99 KNCF 271300\n@pil\nTHIS IS A COMMUNICATIONS TEST MESSAGE ORIGINATING FROM THE NCF",
            true,
        ),
        (
            "WOUS99 KNCF 271300\n@pil\nTHIS IS A COMMUNICATIONS TEST MESSAGE ORIGINATING FROM THE",
            false,
        ),
    ] {
        let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
            "notice.txt",
            message.as_bytes(),
        ));
        assert_eq!(
            matches!(classify(&envelope), ClassificationCandidate::WmoTest(_)),
            expected,
            "{message}"
        );
    }
}

#[test]
fn wmo_metar_strategy_returns_metar_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SAGL31.TXT",
        b"000 \nSAGL31 BGGH 070200\nMETAR BGKK 070220Z AUTO VRB02KT 9999NDV OVC043/// M03/M08 Q0967=\n",
    ));

    assert!(matches!(
        classify(&envelope),
        ClassificationCandidate::Metar(_)
    ));
}

#[test]
fn wmo_taf_strategy_returns_taf_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "TAFWBCFJ.TXT",
        b"000 \nFTXX01 KWBC 070200\nTAF AMD\nWBCF 070244Z 0703/0803 18012KT P6SM SCT050\n",
    ));

    assert!(matches!(
        classify(&envelope),
        ClassificationCandidate::Taf(_)
    ));
}

#[test]
fn area_forecast_narrative_does_not_consume_the_first_appended_taf() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "R.TXT",
        b"FAKU40 NFFN 291400\nISLAND AREA FORECAST VALID FROM 291600 UTC\nCLOUD: FEW-SCT CU 015-030.\nTAF NCPY 282323Z 2900/2912 07007KT 9999 FEW015=\nTAF NCMH 282324Z NIL=\n",
    ));
    let ClassificationCandidate::Taf(candidate) = classify(&envelope) else {
        panic!("expected appended forecasts");
    };
    assert!(candidate.issues.is_empty());
    assert_eq!(candidate.bulletin.station, "NCPY");
    assert_eq!(candidate.bulletin.issue_time, "282323Z");
    assert_eq!(candidate.bulletin.valid_to.as_deref(), Some("2912"));
    assert_eq!(candidate.bulletin.reports.len(), 2);
    assert_eq!(candidate.bulletin.reports[1].station, "NCMH");
    assert!(candidate.bulletin.reports[1].nil);
}

#[test]
fn area_forecast_keeps_first_taf_failure_and_amendment() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "R.TXT",
        b"FAXX41 KWBC 291500\nCLOUD: FEW\nTAF AMD\nKABC BAD=\nKDEF 291515Z NIL=\n",
    ));
    let ClassificationCandidate::Taf(candidate) = classify(&envelope) else {
        panic!("expected surviving forecast");
    };
    assert_eq!(candidate.issues.len(), 1);
    assert_eq!(candidate.issues[0].code, "invalid_taf_report");
    assert_eq!(candidate.bulletin.station, "KDEF");
    assert!(candidate.bulletin.amendment);
}

#[test]
fn wmo_multipart_taf_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "TAFMD1.TXT",
        b"FTXX99 KWBC 072303 RRB\nTAF\nPART 1 OF 2 TAF SBBE 072110Z 0800/0824 05005KT 9999 FEW040\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "multipart_taf_bulletin");
    assert_eq!(candidate.code, "unsupported_multipart_taf_bulletin");
}

#[test]
fn wmo_dcp_strategy_returns_dcp_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "MISDCPSV.TXT",
        b"SXMS50 KWAL 070258\n83786162 066025814\n16.23\n003\n137\n071\n088\n12.9\n137\n007\n00000\n 42-0NN  45E\n",
    ));

    assert!(matches!(
        classify(&envelope),
        ClassificationCandidate::Dcp(_)
    ));
}

#[test]
fn wmo_sigmet_strategy_returns_sigmet_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "WVID21.TXT",
        b"WVID21 WAAA 090100\nWAAF SIGMET 05 VALID 090100/090700 WAAA-\nWAAF UJUNG PANDANG FIR VA ERUPTION MT IBU=\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "international_sigmet_bulletin");
    assert_eq!(candidate.code, "unsupported_international_sigmet_bulletin");
}

#[test]
fn wmo_airmet_returns_unsupported_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "WAAB31.TXT",
        b"WAAB31 LATI 090038\nLAAA AIRMET 1 VALID 090100/090500 LATI-\nLAAA TIRANA FIR MOD ICE=\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "airmet_bulletin");
    assert_eq!(candidate.code, "unsupported_airmet_bulletin");
}

#[test]
fn wmo_canadian_text_returns_unsupported_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "FPCN11.TXT",
        b"FPCN11 CWWG 090059 AAD\nUPDATED FORECASTS FOR SOUTHERN MANITOBA ISSUED BY ENVIRONMENT CANADA\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "canadian_text_bulletin");
    assert_eq!(candidate.code, "unsupported_canadian_text_bulletin");
}

#[test]
fn wmo_canadian_surface_observation_routes_to_metar_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SAHOURLY.TXT",
        b"SACN74 CWAO 090000 RRC\n\nNPL SA 0000 AUTO8 M M M=\n",
    ));

    assert!(matches!(
        classify(&envelope),
        ClassificationCandidate::Metar(_)
    ));
}

#[test]
fn wmo_canadian_tornado_warning_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "TORW11CN.TXT",
        b"WFCN11 CWTO 090100\nTORNADO WARNING FOR SOUTHERN ONTARIO.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "canadian_tornado_warning_bulletin");
    assert_eq!(
        candidate.code,
        "unsupported_canadian_tornado_warning_bulletin"
    );
}

#[test]
fn wmo_canadian_severe_thunderstorm_warning_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SVRW11CN.TXT",
        b"WUCN11 CWWG 090100\nSEVERE THUNDERSTORM WARNING FOR SOUTHERN MANITOBA.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(
        candidate.family,
        "canadian_severe_thunderstorm_warning_bulletin"
    );
    assert_eq!(
        candidate.code,
        "unsupported_canadian_severe_thunderstorm_warning_bulletin"
    );
}

#[test]
fn wmo_canadian_tropical_cyclone_public_information_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SPSN31CN.TXT",
        b"WOCN31 CWHX 090100\nPUBLIC TROPICAL CYCLONE INFORMATION FOR ATLANTIC CANADA.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(
        candidate.family,
        "canadian_tropical_cyclone_public_information"
    );
    assert_eq!(
        candidate.code,
        "unsupported_canadian_tropical_cyclone_public_information"
    );
}

#[test]
fn wmo_canadian_tropical_cyclone_watch_warning_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "HAFN31CN.TXT",
        b"WTCN31 CWHX 090100\nTROPICAL CYCLONE WATCHES AND WARNINGS FOR ATLANTIC CANADA.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(
        candidate.family,
        "canadian_tropical_cyclone_watch_warning_bulletin"
    );
    assert_eq!(
        candidate.code,
        "unsupported_canadian_tropical_cyclone_watch_warning_bulletin"
    );
}

#[test]
fn wmo_canadian_tropical_cyclone_technical_discussion_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "HADN31CN.TXT",
        b"FXCN31 CWHX 090100\nTECHNICAL DISCUSSION FOR TROPICAL CYCLONE CONDITIONS.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(
        candidate.family,
        "canadian_tropical_cyclone_technical_discussion"
    );
    assert_eq!(
        candidate.code,
        "unsupported_canadian_tropical_cyclone_technical_discussion"
    );
}

#[test]
fn wmo_canadian_storm_summary_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SUMN31CN.TXT",
        b"WWCN31 CWHX 090100\nCANADIAN STORM SUMMARY FOR ATLANTIC CANADA.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "canadian_storm_summary");
    assert_eq!(candidate.code, "unsupported_canadian_storm_summary");
}

#[test]
fn wmo_canadian_special_weather_statement_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "SPSWULCN.TXT",
        b"WOCN10 CWUL 090100\nSPECIAL WEATHER STATEMENT FOR QUEBEC.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "canadian_special_weather_statement");
    assert_eq!(
        candidate.code,
        "unsupported_canadian_special_weather_statement"
    );
}

#[test]
fn wmo_canadian_volcanic_ash_routes_to_explicit_unsupported_family() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "ASHN01US.TXT",
        b"FVCN01 CWAO 090100\nVOLCANIC ASH ADVISORY FOR CANADA.\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "canadian_volcanic_ash_bulletin");
    assert_eq!(candidate.code, "unsupported_canadian_volcanic_ash_bulletin");
}

#[test]
fn wmo_international_pirep_returns_unsupported_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "PIREP.TXT",
        b"UAJP71 RJFF 171210\n\nPIREP MOD TURB OBSD AT 1210 SANOR F340 REPORTED BY A320\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.family, "international_pirep_bulletin");
    assert_eq!(candidate.code, "unsupported_international_pirep_bulletin");
}

#[test]
fn unknown_valid_wmo_returns_generic_unsupported_candidate() {
    let envelope = ParsedEnvelope::build(NormalizedInput::from_input(
        "UNKNOWN.TXT",
        b"ABCD12 EFGH 090000\nSOME UNKNOWN BODY\n",
    ));

    let ClassificationCandidate::UnsupportedWmo(candidate) = classify(&envelope) else {
        panic!("expected unsupported WMO candidate");
    };

    assert_eq!(candidate.code, "unsupported_wmo_bulletin");
}
