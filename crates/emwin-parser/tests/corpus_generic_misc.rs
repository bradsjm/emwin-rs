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
    let body = "NZUS99 KBOU 280100\nHRRBOU\nTemperature/Moisture Readings around the Region\nAir Wet Dew Wind Heat WetBlb RHH2O Wind\nTemp Bulb Point Chill Index Globe Ice mph\nDAMAGED\nDenver Int'l Airport   39.9F  29.1F   8.1F  30.8F    M      M    26.3%   WNW\n1655.37 m /  5431 ft    4.4C  -1.6C -13.3C  -0.7C    M      M           18.4\nSteamboat Springs      25.9F  22.6F  16.7F  25.9F    M      M    67.8%  CALM\n2096.41 m /  6878 ft   -3.4C  -5.2C  -8.5C  -3.4C    M      M    64.5%";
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
        let p = emwin_parser::enrich_product(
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
