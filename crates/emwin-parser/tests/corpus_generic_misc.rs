//! Verify real bulletin routing and printed values that replay snapshots cannot certify.
//! OMR buoy tables, TID coastal prose and CGR station reports formerly fell through as
//! unstructured text. Other layouts do not exercise these headings and field boundaries.
mod common;

use common::{assert_family, assert_generic_body, enrich, fixture_cases};

fn assert_bodyless_text_product(case: &common::FixtureCase) {
    let enrichment = enrich(case);
    assert_family(&enrichment, "nws_text_product", case);
    assert!(
        enrichment.body.is_none(),
        "{} -> expected no extracted body",
        case.name
    );
}

#[test]
fn nearshore_forecasts_preserve_standalone_marine_sections() {
    for case in fixture_cases("generic", "nearshore_marine_forecast") {
        let product = enrich(&case);
        assert_generic_body(&product, &case);
        let (zones, expires) = if case.name.ends_with("NSHGRBUS.TXT") {
            (
                vec![vec![521, 522], vec![541, 542, 543]],
                "2026-12-29T23:00:00Z",
            )
        } else {
            assert!(case.name.ends_with("NSHGRRUS.TXT"));
            (
                (844..=849).rev().map(|id| vec![id]).collect(),
                "2026-12-30T09:00:00Z",
            )
        };
        let sections = product
            .body
            .as_ref()
            .unwrap()
            .as_generic()
            .unwrap()
            .ugc
            .as_ref()
            .unwrap();
        assert_eq!(
            sections.len(),
            zones.len(),
            "{}: one section per zone header",
            case.name
        );
        for (section, expected) in sections.iter().zip(zones) {
            assert_eq!(
                section.expires,
                expires.parse::<chrono::DateTime<chrono::Utc>>().unwrap()
            );
            assert_eq!(
                section.marine_zones["LM"]
                    .iter()
                    .map(|area| area.id)
                    .collect::<Vec<_>>(),
                expected,
                "{}: zone range or order",
                case.name
            );
        }
        assert_eq!(
            product.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Parsed
        );
    }
}

#[test]
fn marine_forecasts_distinguish_explicit_synopses_from_individual_zones() {
    let mut metrics = emwin_parser::ExtractionMetrics::default();
    for family in ["coastal_waters_forecast", "offshore_forecast"] {
        for case in fixture_cases("generic", family) {
            let (prefix, ids, end) = if case.name.contains("CWFSEW") {
                (
                    "PZ",
                    &[
                        100, 150, 153, 156, 170, 173, 176, 130, 131, 132, 134, 133, 135, 110,
                    ][..],
                    "2026-12-30T10:30:00Z",
                )
            } else if case.name == "CWFEKA.TXT" {
                ("PZ", &[400, 450, 470, 455, 475][..], "2026-12-30T11:30:00Z")
            } else if case.name.contains("CWFSGX") {
                ("PZ", &[700, 740, 745][..], "2026-12-30T10:30:00Z")
            } else if case.name.contains("OFFHFO") {
                ("PH", &[105, 180][..], "2026-12-29T22:15:00Z")
            } else {
                assert!(case.name.contains("OFFN02") || case.name.contains("OFFN03"));
                assert_bodyless_text_product(&case);
                let product = enrich(&case);
                assert!(product.extraction_quality().expected_extraction);
                let q = product.extraction_quality_with_source(&case.bytes);
                assert_eq!(q.outcome, emwin_parser::ExtractionOutcome::Unstructured);
                assert!(!q.expected_extraction, "{}", case.name);
                continue;
            };
            let product = enrich(&case);
            assert_generic_body(&product, &case);
            let sections = product
                .body
                .as_ref()
                .unwrap()
                .as_generic()
                .unwrap()
                .ugc
                .as_ref()
                .unwrap();
            assert_eq!(sections.len(), ids.len(), "{}", case.name);
            for (section, &id) in sections.iter().zip(ids) {
                assert_eq!(
                    section.expires,
                    end.parse::<chrono::DateTime<chrono::Utc>>().unwrap()
                );
                let zones = &section.marine_zones[prefix];
                assert_eq!(zones.len(), 1);
                assert_eq!(zones[0].id, id, "{}", case.name);
                assert_eq!(section.marine_synopsis, id == ids[0], "{}", case.name);
                if id == ids[0] {
                    assert_eq!(
                        (zones[0].name, zones[0].lat, zones[0].lon),
                        (None, None, None)
                    );
                }
            }
            let q = product.extraction_quality_with_source(&case.bytes);
            assert!(q.expected_extraction);
            assert_eq!(q.ugc_identifiers, ids.len());
            assert!(product.issues.is_empty());
            assert_eq!(q.synopsis_ugc_identifiers, 1, "{}", case.name);
            assert_eq!(q.unknown_ugc_identifiers, 0, "{}", case.name);
            assert_eq!(q.outcome, emwin_parser::ExtractionOutcome::Parsed);
            metrics.record(&q);
        }
    }
    assert_eq!(metrics.totals.ugc_identifiers_total, 24);
    assert_eq!(metrics.totals.synopsis_ugc_identifiers_total, 4);
    assert_eq!(
        metrics.families["nws_text_product"].synopsis_ugc_identifiers_total,
        4
    );
}

#[test]
fn synopsis_requires_an_adjacent_heading_and_one_unnamed_marine_code() {
    let quality = |pil: &str, body: &str| {
        let source = format!("FZUS56 KSEW 292127\n{pil}SEW\n{body}");
        common::inline(&format!("{pil}SEW.TXT"), source.as_bytes()).extraction_quality()
    };
    let heading = ".SYNOPSIS FOR WASHINGTON...";
    for pil in ["CWF", "NSH", "OFF"] {
        let q = quality(
            pil,
            &format!("PZZ898-301030-\n{heading}\n$$\nPZZ899-301030-\nOffshore waters"),
        );
        assert_eq!(
            (
                q.ugc_identifiers,
                q.synopsis_ugc_identifiers,
                q.unknown_ugc_identifiers
            ),
            (2, 1, 1),
            "{pil}"
        );
        assert_eq!(q.outcome, emwin_parser::ExtractionOutcome::Partial);
    }
    assert_eq!(quality("CWF", "PZZ898-301030-").unknown_ugc_identifiers, 1);
    for data in [
        "PZZ898-301030-\n$$",
        "PZZ898-301030-\nAn intervening line",
        "PZZ898-301030-ATTACHED",
        "PZZ898-899-301030-",
        "PZZ898-301030-\nPZZ150-301030-",
    ] {
        let q = quality("CWF", &format!("{data}\n{heading}"));
        assert_eq!(q.synopsis_ugc_identifiers, 0, "{data}");
        assert!(q.unknown_ugc_identifiers > 0, "{data}");
    }
    for line in [
        "See synopsis for the coast",
        "Synopsis forecast",
        ".Synopsis for",
        ".Synopsis for ...",
        ".SYNOPSIS...",
        ".SYNOPSIS...\nWind follows on a separate line",
        ".SYNOPSIS..Wind",
        "SYNOPSIS...Wind",
        ".SYNOPSIS....Wind",
    ] {
        assert_eq!(
            quality("OFF", &format!("PZZ899-301030-\n{line}")).unknown_ugc_identifiers,
            1
        );
    }
    let other = quality("AFD", &format!("PZZ898-301030-\n{heading}"));
    assert_eq!(
        (
            other.synopsis_ugc_identifiers,
            other.unknown_ugc_identifiers
        ),
        (0, 1)
    );
    let warning = quality(
        "CWF",
        &format!("PZZ898-301030-\n{heading}\n/O.NEW.KSEW.SC.Y.0012.261229T2127Z-261230T1030Z/"),
    );
    assert_eq!(
        (
            warning.synopsis_ugc_identifiers,
            warning.unknown_ugc_identifiers
        ),
        (0, 1)
    );
}

#[test]
fn marine_events_keep_segment_ownership_and_diagnostics() {
    for pil in ["NSH", "CWF", "OFF"] {
        let source = "FZUS53 KGRB 291936\nNSHGRB\nLMZ521-292300-\n/O.NEW.KGRB.SC.Y.0012.261229T1936Z-261229T2300Z/\n$$\nLMZ522-292300-";
        let source = source.replace("NSH", pil);
        let filename = format!("{pil}GRB.TXT");
        let product = common::inline(&filename, source.as_bytes());
        let segments = &product
            .body
            .as_ref()
            .unwrap()
            .as_vtec_event()
            .unwrap()
            .segments;
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].ugc_sections.len(), 1);
        assert_eq!(segments[0].ugc_sections[0].marine_zones["LM"][0].id, 521);
        let damaged = common::inline(&filename, source.replace(".0012.", ".bad.").as_bytes());
        assert!(damaged.body.is_none());
        assert_eq!(damaged.issues.len(), 1);
        let (body, issues) = emwin_parser::enrich_body("LMZ521-292300-", pil, None);
        assert!(body.is_none());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "missing_reference_time");
    }
}

#[test]
fn caribou_rainfall_record_preserves_printed_comparison_in_detail() {
    for case in fixture_cases("generic", "record_event_report") {
        let product = enrich(&case);
        assert_generic_body(&product, &case);
        assert_eq!(
            product.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Parsed
        );
        let detail = serde_json::to_value(emwin_parser::detail_product_v2(&product)).unwrap();
        assert_eq!(
            detail["body"],
            serde_json::json!({
                "kind":"generic", "record_rainfall":[{
                    "location":"CARIBOU ME", "amount_inches":1.34,
                    "previous_amount_inches":1.09, "previous_year":1967
                }]
            })
        );
    }
}

#[test]
fn record_rainfall_rejects_damage_without_consuming_siblings_or_ugc() {
    use emwin_parser::ExtractionOutcome;
    let parse = |body: &str| {
        common::inline(
            "RERCAR.TXT",
            format!("SXUS71 KCAR 292137\nRERCAR\n{body}\n").as_bytes(),
        )
    };
    let record = "A RECORD RAINFALL OF 1.34 INCHES WAS SET AT Caribou ME TODAY.\nTHIS BREAKS THE OLD RECORD OF 1.09 INCHES SET IN 1967.";
    for broken in [
        record.replace("1.34 ", "1.34"),
        record.replace("1.09", "1.0\n9"),
        record.replace("1.34", "1\u{0}.34"),
        record.replace("INCHES", "CM"),
        record.replace("1.09", "1.35"),
        record.replace("1967.", "1967"),
        record.replace("1967.", "196."),
        record.split_once('\n').unwrap().0.to_owned(),
    ] {
        let invalid = parse(&broken);
        assert!(invalid.body.is_none());
        assert_eq!(invalid.issues.len(), 1);
        assert_eq!(invalid.issues[0].code, "invalid_record_rainfall");
        assert_eq!(
            invalid.extraction_quality().outcome,
            ExtractionOutcome::Malformed
        );
        let other = record
            .replace("Caribou ME", "Bangor ME")
            .replace("1.09", "0.00");
        let mixed = parse(&format!("MEZ002-292300-\n{record}\n{broken}\n{other}\n$$"));
        assert_eq!(mixed.issues.len(), 1);
        assert_eq!(
            mixed.extraction_quality().outcome,
            ExtractionOutcome::Partial
        );
        let body = mixed.body.as_ref().unwrap().as_generic().unwrap();
        assert_eq!(body.ugc.as_ref().unwrap().len(), 1);
        let rows = body.record_rainfall.as_ref().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].location, "Caribou ME");
        assert_eq!(rows[1].location, "Bangor ME");
        assert_eq!(rows[1].previous_amount_inches, 0.0);
    }
    for unrelated in [
        "A RECORD TEMPERATURE OF 70 WAS SET.",
        "A RECORD RAINFALL SUMMARY",
        "...RECORD RAINFALL SET AT CARIBOU ME...",
    ] {
        let product = parse(unrelated);
        assert!(product.body.is_none() && product.issues.is_empty());
    }
    let other = common::inline(
        "PNSCAR.TXT",
        format!("NOUS41 KCAR 292137\nPNSCAR\n{record}").as_bytes(),
    );
    assert!(other.body.is_none());
}

#[test]
fn only_an_explicit_empty_coast_guard_table_exempts_extraction() {
    for case in fixture_cases("generic", "coast_guard_surface_report") {
        let product = enrich(&case);
        assert!(product.extraction_quality().expected_extraction);
        let quality = product.extraction_quality_with_source(&case.bytes);
        assert_eq!(
            quality.outcome,
            emwin_parser::ExtractionOutcome::Unstructured
        );
        assert!(!quality.expected_extraction);
        let raw = std::str::from_utf8(&case.bytes).unwrap();
        for tail in [
            "",
            "NO REPORT",
            "NO REPORTS RECEIVED FROM P44",
            "P44 PC10 / NW05\nNO REPORTS",
            "NO REPORTS\nP44 PC10 / NW05",
        ] {
            let bytes = raw.replace("NO REPORTS", tail);
            let product = common::inline(&case.name, bytes.as_bytes());
            assert!(
                product
                    .extraction_quality_with_source(bytes.as_bytes())
                    .expected_extraction,
                "{tail}"
            );
        }
    }
}

#[test]
fn empty_or_damaged_offshore_forecasts_still_count() {
    for body in [
        "$$",
        "NAVTEX Marine Forecast for NE\n.SYNOPSIS...Rain",
        "NAVTEX Marine Forecast for NE\n.TONIGHT...Wind\nANZ100-999999-",
        "NAVTEX Marine Forecast for NE\n.TONIGHT...Wind\n/O.NEW.KBOX.SC.Y.bad.261229T1900Z-261229T2200Z/",
    ] {
        let bytes = format!("FZNT24 KWNM 292125\nOFFN02\n{body}");
        let product = common::inline("OFFN02.TXT", bytes.as_bytes());
        let q = product.extraction_quality_with_source(bytes.as_bytes());
        assert!(q.expected_extraction, "{body}");
        if body.contains("999999") || body.contains(".bad.") {
            assert_eq!(q.outcome, emwin_parser::ExtractionOutcome::Malformed);
        }
    }
}

#[test]
fn optional_geography_does_not_count_prose_as_a_missed_extraction() {
    for family in ["area_forecast_discussion", "public_information_statement"] {
        for case in fixture_cases("generic", family) {
            let mut product = enrich(&case);
            assert_family(&product, "nws_text_product", &case);
            let quality = product.extraction_quality_with_source(&case.bytes);
            assert_eq!(
                quality.outcome,
                emwin_parser::ExtractionOutcome::Unstructured,
                "{}: prose has no formal UGC block",
                case.name
            );
            assert!(
                !quality.expected_extraction,
                "{}: optional geography",
                case.name
            );
            product.header = None;
            assert_eq!(
                product.extraction_quality(),
                quality,
                "{}: PIL fallback",
                case.name
            );
        }
    }
}

#[test]
fn optional_geography_still_counts_formal_and_damaged_ugc() {
    for pil in ["AFD", "PNS"] {
        let quality = |ugc| {
            common::inline(
                "REPORT.TXT",
                format!("NOUS43 KJKL 281935\n{pil}JKL\n{ugc}\n$$").as_bytes(),
            )
            .extraction_quality()
        };
        let parsed = quality("KYZ050-282300-");
        assert!(parsed.expected_extraction);
        assert_eq!(parsed.ugc_identifiers, 1);
        let damaged = quality("KYZ050-289900-");
        assert!(damaged.expected_extraction);
        assert_eq!(damaged.outcome, emwin_parser::ExtractionOutcome::Malformed);
    }
    let forecast = common::inline("ZFPJKL.TXT", b"FPUS53 KJKL 281935\nZFPJKL\nForecast");
    assert!(forecast.extraction_quality().expected_extraction);
}

#[test]
fn forecast_discussion_keeps_aviation_prose() {
    for line in [
        "METAR observations and area webcams indicate low clouds and fog",
        "SPECI reports indicate low ceilings.",
    ] {
        let source = format!("FXUS63 KGRB 290512\nAFDGRB\nArea Forecast Discussion\n\n{line}\n$$");
        let result = emwin_parser::enrich_product("AFDGRB.TXT", source.as_bytes());
        assert_eq!(result.family, Some("nws_text_product"));
        assert!(result.issues.is_empty());
    }
}

#[test]
fn airport_weather_warning_corpus_uses_generic_body() {
    for case in fixture_cases("generic", "airport_weather_warning") {
        let enrichment = enrich(&case);
        assert_generic_body(&enrichment, &case);
        if case.name == "AWWUNVPA.TXT" {
            let body = enrichment
                .body
                .as_ref()
                .and_then(|body| body.as_generic())
                .unwrap_or_else(|| panic!("{} -> expected generic body", case.name));
            assert!(
                body.latlon
                    .as_ref()
                    .is_some_and(|polygons| !polygons.is_empty()),
                "{} -> expected LAT...LON geometry",
                case.name
            );
        }
    }
}

#[test]
fn coastal_and_buoy_headers_route_to_their_published_columns() {
    for (name, text) in [
        (
            "OSOJAX",
            "SXUS52 KJAX 280510
OSOJAX
CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
CECIL FIELD    CLOUDY    50  50 100 NW5       30.05F",
        ),
        (
            "OSOCHS",
            "SXUS52 KCHS 280510
OSOCHS
CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Waterfront Prk   N/A     45  42  89 NW15      29.81S
STATION/POSITION TIME  TEMP    WIND        PRES    WAVE   SWELL
                       AIR SEA DIR/SP/G            HT/PER HT/PER/DIR
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S/D)
Buoy 41004       0450   52 69  300/ 23/ 29 1013.1R   6/ 8   3/ 90/ 8",
        ),
        (
            "BOYEKA",
            "NZUS66 KEKA 280550
BOYEKA
STATION/POSITION TIME  TEMP    WIND        PRES    WAVE   WND WV SWELL
                       AIR SEA DIR/SP/G            HT/PER HT/PER HT/PER/DIR
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S) (FT/S/D)
46246 OS Papa    0456      45                N/A    13/20   8/10  11/280/20",
        ),
    ] {
        let product = emwin_parser::enrich_product(&format!("{name}.TXT"), text.as_bytes());
        assert_eq!(product.family, Some("rwr_bulletin"), "{name}");
        assert!(product.issues.is_empty(), "{name}: {:?}", product.issues);
        let sections = &product.parsed.as_ref().unwrap().as_rwr().unwrap().sections;
        if name.starts_with("OSO") {
            assert_eq!(
                sections[0].observations[0].temperature_f,
                Some(if name == "OSOJAX" { 50 } else { 45 })
            );
        }
        if name != "OSOJAX" {
            let row = &sections.last().unwrap().marine_observations[0];
            assert_eq!(
                (row.swell_direction_degrees, row.swell_period_s),
                if name == "OSOCHS" {
                    (Some(90), Some(8))
                } else {
                    (Some(280), Some(20))
                }
            );
        }
    }
}

#[test]
fn labeled_guidance_preserves_years_and_recovers_after_a_damaged_period() {
    let header = "FXUS99 PAFC 280145\nAAGAAK\nGuidance for: PAAK (Atka, AK) issued at 0145 UTC 28 Dec 2027\n";
    let periods = "Forecast period: bad\nWinds: calm\nForecast period: 0400 to 0500 UTC 28 December 2026\nForecast type: TEMPORARY: less than half\nWinds: missing\nVisibility: 6 or more sm\nCeiling: 5000 feet AGL\nClouds: overcast\nWeather: -SHSN (light snow showers)";
    let p = emwin_parser::enrich_product("AAGAAK.TXT", format!("{header}{periods}").as_bytes());
    assert_eq!(p.family, Some("aag_bulletin"));
    assert_eq!(p.issues[0].code, "invalid_aag_period");
    let a = p.parsed.as_ref().unwrap().as_aag().unwrap();
    assert_eq!(a.station, "PAAK");
    assert_eq!(a.location, "Atka, AK");
    assert_eq!(a.issued, "0145 UTC 28 Dec 2027");
    assert_eq!(a.periods.len(), 1);
    assert_eq!(a.periods[0].forecast_type, "TEMPORARY: less than half");
    assert_eq!(a.periods[0].winds, "missing");
    assert!(a.periods[0].period.ends_with("2026"));
    assert_eq!(
        a.periods[0].weather.as_deref(),
        Some("-SHSN (light snow showers)")
    );
    let empty = emwin_parser::enrich_product("AAGAAK.TXT", header.as_bytes());
    assert!(empty.parsed.is_none());
    assert_eq!(empty.issues[0].code, "invalid_aag_bulletin");
}

#[test]
fn hourly_temperature_tables_recover_at_next_station_without_stealing_its_elevation() {
    let body = "NZUS99 KBOU 280100\nHRRBOU\nCurrent Regional Observations\nAir Wet Dew Wind Heat WetBlb RHH2O Wind\nTemp Bulb Point Chill Index Globe Ice mph\nDAMAGED\nDenver Int'l Airport   39.9F  29.1F   8.1F  30.8F    M      M    26.3%   WNW\n1655.37 m /  5431 ft    4.4C  -1.6C -13.3C  -0.7C    M      M           18.4\nSteamboat Springs      25.9F  22.6F  16.7F  25.9F    M      M    67.8%  CALM\n2096.41 m /  6878 ft   -3.4C  -5.2C  -8.5C  -3.4C    M      M    64.5%";
    let p = emwin_parser::enrich_product("HRRBOU.TXT", body.as_bytes());
    assert_eq!(p.family, Some("hrr_bulletin"));
    assert_eq!(p.issues.len(), 1);
    assert_eq!(p.issues[0].code, "invalid_hrr_station");
    let s = &p.parsed.as_ref().unwrap().as_hrr().unwrap().stations;
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].elevation_ft, 5431);
    assert_eq!(s[0].fahrenheit.air, Some(39.9));
    assert_eq!(s[0].celsius.wet_bulb, Some(-1.6));
    assert_eq!(s[0].humidity_ice_percent, None);
    assert_eq!(s[0].wind_mph, Some(18.4));
    assert_eq!(s[1].humidity_ice_percent, Some(64.5));
    assert_eq!(s[1].wind_mph, Some(0.0));
    let p =
        emwin_parser::enrich_product("HRRBOU.TXT", body.replace("Ice mph", "Ice kts").as_bytes());
    assert_eq!(p.family, Some("nws_text_product"));
}

#[test]
fn hourly_city_layout_uses_roundup_without_requiring_title() {
    let p=emwin_parser::enrich_product("HRRKS.TXT",b"NZUS53 KTOP 280100\nHRRKS\nCITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS\nBILLINGS       MOSUNNY   41  22  46 W13       30.12F");
    assert_eq!(p.pil.as_deref(), Some("HRR"));
    assert_eq!(p.family, Some("rwr_bulletin"));
    assert_eq!(
        p.parsed.unwrap().as_rwr().unwrap().sections[0]
            .observations
            .len(),
        1
    );
}

#[test]
fn other_surface_observations_require_a_roundup_table() {
    let table=b"SXUS52 KTAE 271915\nOSOTAE\nNorth Florida Weather Roundup\nCITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS\nBILLINGS       MOSUNNY   41  22  46 W13       30.12F";
    let p = emwin_parser::enrich_product("OSOTAE.TXT", table);
    assert_eq!(p.family, Some("rwr_bulletin"));
    assert_eq!(p.pil.as_deref(), Some("OSO"));
    assert_eq!(
        p.parsed.unwrap().as_rwr().unwrap().sections[0]
            .observations
            .len(),
        1
    );
    let other=b"SXUS52 KILM 271915\nOSOILM\nLOCAL MESONET OBSERVATIONS\n.SELECTED COASTAL OBSERVATIONS...\nOBS    ---WIND MPH---";
    let p = emwin_parser::enrich_product("OSOILM.TXT", other);
    assert_eq!(p.family, Some("nws_text_product"));
    assert!(p.issues.is_empty());
}

#[test]
fn water_temperature_only_tables_keep_missing_readings_distinct_from_zero() {
    let source=b"SXUS51 KAKQ 280511\nOSOAKQ\nMARINE/BUOY REPORTS\nSTATION/POSITION TEMP\n                 SEA\n                 (F)\nOCEAN CITY INLET 51\nBUOY 44009\nCAPE HENRY BUOY  52\n$$";
    let p = emwin_parser::enrich_product("OSOAKQ.TXT", source);
    assert!(p.issues.is_empty(), "{:?}", p.issues);
    let rows = &p.parsed.as_ref().unwrap().as_rwr().unwrap().sections[0].marine_observations;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].sea_f, Some(51));
    assert_eq!(rows[1].station, "BUOY 44009");
    assert_eq!(rows[1].sea_f, None);
    assert_eq!(rows[2].sea_f, Some(52));
}

#[test]
fn omr_buoy_reports_preserve_printed_measurements_and_table_boundaries() {
    for case in fixture_cases("specialized", "buoy_reports") {
        let product = enrich(&case);
        let table = common::assert_specialized(&product, "local_observations_bulletin", &case, &[])
            .as_local_observations()
            .unwrap();
        assert_eq!(
            product.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Parsed,
            "{}",
            case.name
        );
        let groups = table
            .sections
            .iter()
            .map(|section| {
                let emwin_parser::LocalObservationSection::BuoyReports { rows } = section else {
                    panic!("{}: expected a buoy report table", case.name)
                };
                rows
            })
            .collect::<Vec<_>>();
        let counts = groups.iter().map(|rows| rows.len()).collect::<Vec<_>>();
        let first = &groups[0][0];
        if case.name.ends_with("OMRLWXMD.TXT") {
            assert_eq!(counts, [19], "{}: one complete table", case.name);
            assert_eq!(first.station, "CHESAPEAKE CITY");
            assert_eq!(first.time_utc.as_deref(), Some("2130"));
            assert_eq!((first.air_f, first.sea_f), (Some(45), Some(45)));
            assert_eq!(
                (first.direction_degrees, first.speed_kt, first.gust_kt),
                (Some(360), Some(5), Some(8))
            );
            assert_eq!(first.pressure_mb, Some(1009.0));
            assert_eq!(first.wave_height_ft, None);
            assert_eq!(groups[0][18].station, "DELAWARE BAY");
        } else if case.name.ends_with("OMRAKQVA.TXT") {
            assert_eq!(counts, [17, 26], "{}: repeated header after $$", case.name);
            assert_eq!(first.station, "LEWES DE");
            assert_eq!(groups[0][16].station, "BUOY 44072 YORK");
            assert_eq!(groups[0][16].wave_height_ft, Some(1));
            assert_eq!(groups[1][0].station, "BALTIMORE HARBOR");
            let sparse = &groups[1][16];
            assert_eq!(sparse.station, "CAPE HENRY BUOY");
            assert_eq!((sparse.air_f, sparse.sea_f), (None, Some(54)));
            assert_eq!(
                (sparse.direction_degrees, sparse.speed_kt, sparse.gust_kt),
                (None, None, None)
            );
            assert_eq!((sparse.pressure_mb, sparse.wave_height_ft), (None, Some(3)));
            let offshore = &groups[1][24];
            assert_eq!(offshore.station, "BUOY 41025");
            assert_eq!(offshore.time_utc.as_deref(), Some("2150"));
            assert_eq!(
                (
                    offshore.direction_degrees,
                    offshore.speed_kt,
                    offshore.gust_kt
                ),
                (Some(260), Some(16), Some(21))
            );
            assert_eq!(
                (offshore.pressure_mb, offshore.wave_height_ft),
                (Some(1009.6), Some(5))
            );
            assert_eq!(groups[1][25].station, "CAPE LOOKOUT NC");
        } else {
            panic!("{}: add independent buoy expectations", case.name);
        }
    }
}

#[test]
fn coastal_reports_keep_the_printed_stations_times_and_measurements() {
    for case in fixture_cases("specialized", "coastal_observations") {
        let product = enrich(&case);
        let table = common::assert_specialized(&product, "local_observations_bulletin", &case, &[])
            .as_local_observations()
            .unwrap();
        assert_eq!(
            product.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Parsed,
            "{}",
            case.name
        );
        match table.sections.as_slice() {
            [emwin_parser::LocalObservationSection::SelectedCoastal { rows }]
                if case.name == "TIDACY.TXT" =>
            {
                let expected = [
                    (
                        "Atlantic City Marina",
                        Some(50),
                        Some("bay"),
                        Some(58),
                        Some(6),
                        Some(48),
                        Some(12),
                    ),
                    (
                        "Atlantic City Steel Pier",
                        None,
                        Some("ocean"),
                        Some(58),
                        None,
                        None,
                        None,
                    ),
                    (
                        "Keansburg",
                        Some(49),
                        None,
                        None,
                        Some(8),
                        Some(328),
                        Some(11),
                    ),
                    (
                        "Sandy Hook",
                        Some(49),
                        None,
                        Some(54),
                        Some(9),
                        Some(58),
                        None,
                    ),
                    ("Manasquan", None, None, Some(60), None, None, None),
                    (
                        "Barnegat Light",
                        Some(54),
                        Some("inlet"),
                        Some(56),
                        Some(6),
                        Some(59),
                        Some(28),
                    ),
                    (
                        "Cape May Coast Guard Base",
                        Some(51),
                        Some("inlet"),
                        Some(56),
                        Some(12),
                        Some(7),
                        Some(14),
                    ),
                    (
                        "Cape May Ferry",
                        Some(53),
                        None,
                        None,
                        Some(9),
                        Some(41),
                        None,
                    ),
                    (
                        "Cambridge Maryland",
                        Some(51),
                        Some("bay"),
                        Some(57),
                        Some(6),
                        Some(89),
                        None,
                    ),
                    (
                        "Tolchester Beach Maryland",
                        Some(50),
                        Some("bay"),
                        None,
                        Some(7),
                        Some(87),
                        Some(9),
                    ),
                ];
                assert_eq!(rows.len(), expected.len());
                for (r, site) in rows.iter().zip(expected) {
                    assert_eq!(r.time.as_deref(), Some("09 AM Monday"));
                    assert_eq!(
                        (
                            r.location.as_str(),
                            r.air_temperature,
                            r.water_body.as_deref(),
                            r.water_temperature,
                            r.wind_speed_mph,
                            r.wind_direction,
                            r.wind_gust_mph
                        ),
                        site,
                        "{}: {}",
                        case.name,
                        r.location
                    );
                }
            }
            [emwin_parser::LocalObservationSection::CoastGuardReports { rows }]
                if case.name == "CGRSEW.TXT" =>
            {
                let expected = [
                    ("WESTPORT", None, None, None, None),
                    (
                        "PORT ANGELES",
                        Some("NOW"),
                        Some("E"),
                        Some(30),
                        Some("GUST 36"),
                    ),
                    ("POINT WILSON", Some("53S"), Some("S"), Some(19), None),
                    ("POINT NO POINT", Some("97S"), Some("S"), Some(7), None),
                    ("HOOD CANAL BRIDGE", None, None, None, Some("NO RPT")),
                    ("EVGRN PT BRDG", None, None, None, Some("NO RPT")),
                    ("ALKI POINT", Some("91S"), Some("SE"), Some(2), None),
                    ("POINT ROBINSON", Some("99S"), Some("E"), Some(8), None),
                ];
                assert_eq!(rows.len(), expected.len());
                for (i, (r, site)) in rows.iter().zip(expected).enumerate() {
                    assert_eq!(
                        (
                            r.station_name.as_str(),
                            r.station_id.as_deref(),
                            r.wind_direction.as_deref(),
                            r.wind_speed,
                            r.remarks.as_deref()
                        ),
                        site,
                        "{}: {}",
                        case.name,
                        r.station_name
                    );
                    assert_eq!(r.wave.as_deref(), (i == 0).then_some("1211"));
                    assert_eq!(r.wind_gust, (i == 1).then_some(36));
                    assert!(
                        r.air.is_none() && r.weather_visibility.is_none() && r.pressure.is_none()
                    );
                }
            }
            _ => panic!("{}: check the reported coastal layout", case.name),
        }
    }
}

#[test]
fn marine_site_tables_preserve_groups_duplicate_times_and_sparse_columns() {
    for case in fixture_cases("specialized", "local_observations") {
        let product = enrich(&case);
        let table = common::assert_specialized(&product, "local_observations_bulletin", &case, &[])
            .as_local_observations()
            .unwrap();
        assert_eq!(
            product.extraction_quality().outcome,
            emwin_parser::ExtractionOutcome::Parsed,
            "{}",
            case.name
        );
        let mut sites = Vec::new();
        assert_eq!(table.sections.len(), 3);
        for (section, (heading, count)) in table.sections.iter().zip([
            ("Lake Superior/St Marys River", 9),
            ("Lake Huron", 11),
            ("Lake Michigan", 13),
        ]) {
            let emwin_parser::LocalObservationSection::MarineSites { name, rows } = section else {
                panic!("{}: expected a marine site section", case.name)
            };
            assert_eq!(name, heading);
            assert_eq!(rows.len(), count, "{}: {heading}", case.name);
            sites.extend(rows);
        }
        assert_eq!(
            sites[0], sites[1],
            "{}: the source repeats Grand Marais",
            case.name
        );
        assert_eq!(
            sites
                .iter()
                .map(|row| (&row.site, &row.time))
                .collect::<std::collections::HashSet<_>>()
                .len(),
            32
        );
        assert_eq!(sites[0].site, "GRMM4");
        assert_eq!(sites[0].time, "291850Z");
        assert_eq!(sites[0].wind_gust_kt, None);
        assert_eq!(sites[2].site_name, "Point Iroquois");
        assert_eq!(
            (
                sites[2].wind_direction,
                sites[2].wind_speed_kt,
                sites[2].wind_gust_kt
            ),
            (Some(330), Some(12), Some(15))
        );
        assert_eq!(sites[9].site_name, "DeTour Village");
        assert_eq!(sites[9].wave_height_ft, None);
        assert_eq!(sites[9].water_temperature_f, Some(39.74));
        assert_eq!(sites[12].water_temperature_f, Some(37.57));
        assert_eq!(sites[32].site, "KLDM");
    }
}

#[test]
fn marine_only_roundup_routes_without_a_title() {
    for afos in ["RWRBOY", "MAROBS"] {
        let input = format!(
            "NZUS99 KTBW 271913\n{afos}
STATION/POSITION TEMP    WIND        WAVE   SWELL
                 AIR SEA DIR/SP/G    HT/PER HT/PER
                 (F)     (DEG/KT/KT) (FT/S) (FT/S)
22SSE BILOXI     NOT AVBL
105WNW TAMPA      67 72  250/ 16/ 23   2/ 4"
        );
        let p = emwin_parser::enrich_product("MARINE.TXT", input.as_bytes());
        assert!(p.issues.is_empty(), "{:?}", p.issues);
        let section = &p.parsed.as_ref().unwrap().as_rwr().unwrap().sections[0];
        assert!(section.observations.is_empty());
        assert_eq!(section.marine_observations[0].station, "22SSE BILOXI");
        let row = &section.marine_observations[1];
        assert_eq!((row.air_f, row.sea_f), (Some(67), Some(72)));
        assert_eq!(
            (row.direction_degrees, row.speed_kt, row.gust_kt),
            (Some(250), Some(16), Some(23))
        );
        assert_eq!((row.wave_height_ft, row.wave_period_s), (Some(2), Some(4)));
        assert_eq!(row.pressure_mb, None);
    }
}

#[test]
fn regional_weather_roundup_corpus_uses_structured_artifact() {
    for case in fixture_cases("generic", "regional_weather_roundup") {
        let enrichment = enrich(&case);
        assert_family(&enrichment, "rwr_bulletin", &case);
        assert!(
            enrichment.body.is_none(),
            "{} -> expected no extracted body",
            case.name
        );
        assert!(
            enrichment
                .parsed
                .as_ref()
                .and_then(emwin_parser::ProductArtifact::as_rwr)
                .is_some(),
            "{} -> expected RWR artifact",
            case.name
        );
    }
}

#[test]
fn duplicate_dispatch_codes_have_the_same_diagnostics_as_counties() {
    for (header, body, code) in [
        ("FNUS86 KHNX 280611\nFWLHNX", "", "ugc_duplicate_code"),
        ("WWUS86 KHNX 280611\nSPSHNX", "", "ugc_duplicate_code"),
        (
            "WWUS76 KHNX 280611\nNPWHNX",
            "/O.NEW.KHNX.WI.Y.0001.261228T0600Z-261228T0900Z/\n",
            "vtec_segment_duplicate_ugc_code",
        ),
    ] {
        let p = common::inline(
            "HNX.TXT",
            format!("{header}\nECC019-019-280900-\n{body}$$\n").as_bytes(),
        );
        assert!(
            p.issues.iter().any(|issue| issue.code == code),
            "{header} {:?}",
            p.issues
        );
    }
}

#[test]
fn tabular_state_forecast_corpus_uses_structured_artifact() {
    for case in fixture_cases("generic", "tabular_state_forecast") {
        let enrichment = enrich(&case);
        assert_family(&enrichment, "sft_bulletin", &case);
        assert!(
            enrichment.body.is_none(),
            "{} -> expected no extracted body",
            case.name
        );
        let bulletin = enrichment
            .parsed
            .as_ref()
            .and_then(emwin_parser::ProductArtifact::as_sft)
            .unwrap_or_else(|| panic!("{} -> expected SFT artifact", case.name));
        assert_eq!(bulletin.periods.len(), 7, "{}", case.name);
        assert!(
            !bulletin.sections.is_empty()
                && bulletin
                    .sections
                    .iter()
                    .all(|section| !section.stations.is_empty()),
            "{} -> expected station sections",
            case.name
        );
    }
}

#[test]
fn gateway_observations_corpus_uses_generic_body() {
    for case in fixture_cases("generic", "gateway_observations") {
        assert_bodyless_text_product(&case);
    }
}
