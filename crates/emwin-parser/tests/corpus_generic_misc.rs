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
fn tabular_state_forecast_corpus_uses_generic_body() {
    for case in fixture_cases("generic", "tabular_state_forecast") {
        assert_bodyless_text_product(&case);
    }
}

#[test]
fn gateway_observations_corpus_uses_generic_body() {
    for case in fixture_cases("generic", "gateway_observations") {
        assert_bodyless_text_product(&case);
    }
}
