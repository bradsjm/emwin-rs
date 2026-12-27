//! Verify actual issued locations, intervals and risks through the public parser.
use chrono::{TimeZone, Utc};
use emwin_parser::{
    McdCenter, ProductArtifact, SpcOutlookBulletin, enrich_product_at, parse_latlon_polygons,
    parse_latlon_polygons_with_issues,
};

fn parse_spc_outlook_bulletin(text: &str, afos: Option<&str>) -> Option<SpcOutlookBulletin> {
    let product = enrich_product_at(
        &format!("{}.TXT", afos.unwrap()),
        text.as_bytes(),
        "2019-04-30T17:30:00Z".parse().unwrap(),
    );
    match product.parsed? {
        ProductArtifact::SpcOutlook(b) => Some(b),
        _ => None,
    }
}

#[test]
fn coastal_contours_share_the_domain_instead_of_covering_the_continent() {
    let spc = parse_spc_outlook_bulletin(
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY1_marine.txt"),
        Some("PTSDY1"),
    )
    .unwrap();
    // Published interior points from day1otlk_20190509_1630_cat.shp converted to WGS84.
    for (risk, lon, lat) in [
        ("SLGT", -93.5354, 30.3),
        ("MRGL", -88.2456, 36.1223),
        ("TSTM", -113.91035, 37.3495),
        ("TSTM", -83.2922, 34.6),
    ] {
        let area = spc.days[0]
            .outlooks
            .iter()
            .find(|a| a.threshold == risk)
            .unwrap();
        assert!(
            area.polygons.iter().any(|p| emwin_parser::point_in_polygon(
                emwin_parser::GeoPoint { lat, lon },
                &p.points
            )),
            "{risk}"
        );
        assert!(
            area.polygons
                .iter()
                .all(|p| !emwin_parser::point_in_polygon(
                    emwin_parser::GeoPoint {
                        lat: 40.,
                        lon: -105.
                    },
                    &p.points
                )),
            "{risk} crossed the Rockies"
        );
    }
    let Some(ProductArtifact::Ero(ero)) = enrich_product_at(
        "RBG94E.TXT",
        include_bytes!("fixtures/products/specialized/ero/ERO-RBG94E_dblen.txt"),
        "2021-08-17T07:30:00Z".parse().unwrap(),
    )
    .parsed
    else {
        panic!("rainfall")
    };
    for (lon, lat, expected) in [
        (-110., 34., true),
        (-114., 47., true),
        (-82., 30., true),
        (-84., 34., true),
        (-80., 40., true),
        (-81., 28., false),
        (-94., 41., false),
    ] {
        assert_eq!(
            ero.outlooks
                .iter()
                .filter(|o| o.threshold == "MRGL")
                .flat_map(|o| &o.polygons)
                .any(|p| emwin_parser::point_in_polygon(
                    emwin_parser::GeoPoint { lat, lon },
                    &p.points
                )),
            expected,
            "{lat} {lon}"
        );
    }
}

#[test]
fn rejects_inverted_significant_wind_coverage_and_damaged_tokens() {
    let product = parse_spc_outlook_bulletin(
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY1_biggeom2.txt"),
        Some("PTSDY1"),
    )
    .unwrap();
    let winds = product.days[0]
        .outlooks
        .iter()
        .find(|a| a.threshold == "SIGN" && a.category == "WIND")
        .unwrap();
    assert!(winds.polygons.is_empty());
    let damaged=enrich_product_at("PTSDY1.TXT",b"000\nWUUS01 KWNS 031200\nPTSDY1\n\nDAY 1 CONVECTIVE OUTLOOK AREAL OUTLINE\nVALID TIME 031200Z - 041200Z\n... CATEGORICAL ...\nMRGL 49061987 48451952 47761927 47661 49061987\n&&\n", "2026-03-03T12:00:00Z".parse().unwrap());
    assert!(
        damaged
            .issues
            .iter()
            .any(|issue| issue.code == "unresolved_spc_geometry")
    );
    let Some(ProductArtifact::SpcOutlook(parsed)) = damaged.parsed else {
        panic!("SPC bulletin")
    };
    assert!(parsed.days[0].outlooks[0].polygons.is_empty());
}

#[test]
fn reproduces_wpc_2021071322_special() {
    let text = include_str!("fixtures/products/specialized/ero/ERO-RBG94E.txt");
    let Some(ProductArtifact::Ero(bulletin)) = enrich_product_at(
        "RBG94E.TXT",
        text.as_bytes(),
        "2021-07-13T21:56:00Z".parse().unwrap(),
    )
    .parsed
    else {
        panic!("ero bulletin")
    };
    assert_eq!(
        bulletin.valid_from.expect("start").to_rfc3339(),
        "2021-07-13T21:56:00+00:00"
    );
    assert_eq!(
        bulletin.valid_to.expect("end").to_rfc3339(),
        "2021-07-14T12:00:00+00:00"
    );
    // Interior points from all eight polygons in WPC shp_94e_2021071322_special.zip.
    // The text has seven paths. Its Great Lakes path spans two published land polygons.
    for (risk, lon, lat) in [
        ("MRGL", -84.3457, 46.17),
        ("MRGL", -81.1748, 40.445),
        ("MRGL", -101.3055, 43.66),
        ("MRGL", -109.9441, 36.15),
        ("MRGL", -80.3820, 26.785),
        ("SLGT", -75.8818, 42.76),
        ("SLGT", -112.7523, 37.655),
        ("SLGT", -110.8638, 33.965),
    ] {
        assert!(
            bulletin
                .outlooks
                .iter()
                .filter(|area| area.threshold == risk)
                .flat_map(|area| &area.polygons)
                .any(|shape| emwin_parser::point_in_polygon(
                    emwin_parser::GeoPoint { lat, lon },
                    &shape.points
                )),
            "{risk} {lat} {lon}"
        );
    }
    assert!(
        bulletin
            .outlooks
            .iter()
            .flat_map(|area| &area.polygons)
            .all(|shape| !emwin_parser::point_in_polygon(
                emwin_parser::GeoPoint {
                    lat: 39.75,
                    lon: -104.99
                },
                &shape.points
            ))
    );
}

#[test]
fn parses_mixed_case_fields_and_complete_polygon() {
    let fixture = include_str!("fixtures/products/specialized/mcd/MCD_MPD-SWOMCD_301_COR.txt");
    let reference = Utc
        .with_ymd_and_hms(2024, 3, 25, 19, 44, 0)
        .single()
        .expect("valid reference time");
    let Some(ProductArtifact::Mcd(bulletin)) =
        enrich_product_at("SWOMCD.TXT", fixture.as_bytes(), reference).parsed
    else {
        panic!("mcd bulletin")
    };
    assert_eq!(bulletin.center, McdCenter::Spc);
    assert_eq!(bulletin.discussion_number, 301);
    assert!(bulletin.is_correction);
    assert_eq!(
        bulletin.areas_affected.as_deref(),
        Some("southwestern Iowa and far northwestern Missouri")
    );
    assert_eq!(
        bulletin.concerning.as_deref(),
        Some("Severe potential...Watch unlikely")
    );
    assert_eq!(bulletin.watch_probability_percent, Some(5));
    assert_eq!(bulletin.attn_wfo, vec!["DMX", "EAX", "FSD", "OAX"]);
    assert_eq!(
        bulletin.valid_from.as_deref(),
        Some("2024-03-25T19:44:00+00:00")
    );
    assert_eq!(
        bulletin.valid_to.as_deref(),
        Some("2024-03-25T21:45:00+00:00")
    );
    let polygon = bulletin.polygon.expect("mcd polygon");
    assert_eq!(polygon.points[0], (40.27, -95.53));
    assert_eq!(polygon.points.first(), polygon.points.last());
}

#[test]
fn resolves_month_rollover_validity_and_omitted_western_longitudes() {
    let fixture = include_str!("fixtures/products/specialized/mcd/MCD_MPD-SWOMCD_sep1.txt");
    let reference = Utc
        .with_ymd_and_hms(2020, 8, 31, 23, 46, 0)
        .single()
        .expect("valid reference time");
    let Some(ProductArtifact::Mcd(bulletin)) =
        enrich_product_at("SWOMCD.TXT", fixture.as_bytes(), reference).parsed
    else {
        panic!("mcd bulletin")
    };
    assert_eq!(
        bulletin.valid_from.as_deref(),
        Some("2020-09-01T00:05:00+00:00")
    );
    assert_eq!(
        bulletin.valid_to.as_deref(),
        Some("2020-09-01T01:15:00+00:00")
    );
    assert_eq!(bulletin.areas_affected.as_deref(), Some("Central Texas"));
    let polygon = bulletin.polygon.expect("mcd polygon");
    assert_eq!(polygon.points[0], (31.79, -99.86));
    assert_eq!(polygon.points[1], (31.44, -100.68));
}

#[test]
fn missing_storm_location_is_not_a_point() {
    let p = enrich_product_at(
        "LSRBOX.TXT",
        include_bytes!("fixtures/products/specialized/lsr/LSR-LSRBOX.txt"),
        "2015-12-29T18:23:00Z".parse().unwrap(),
    );
    assert!(p.parsed.is_none());
    assert!(
        p.issues
            .iter()
            .any(|issue| issue.code == "invalid_lsr_bulletin")
    );
}

#[test]
fn birmingham_fixture_resolves_local_observation_to_utc() {
    let text =
        include_str!("fixtures/products/specialized/lsr/202603100015-KBMX-NWUS54-LSRBMX.txt");
    let product = enrich_product_at(
        "LSRBMX.TXT",
        text.as_bytes(),
        "2026-03-10T00:15:00Z".parse().unwrap(),
    );
    let issues = product.issues;
    let Some(ProductArtifact::Lsr(bulletin)) = product.parsed else {
        panic!("lsr bulletin")
    };

    assert!(issues.is_empty());
    let report = &bulletin.reports[0];
    assert_eq!(report.valid.as_deref(), Some("2026-03-09T23:50:00+00:00"));
    assert_eq!(report.raw_time, "0650 PM");
    assert_eq!(report.raw_date, "03/09/2026");
    assert_eq!(report.time_zone.as_deref(), Some("CDT"));
    assert_eq!(report.event_text, "Tstm Wnd Dmg");
    assert_eq!(report.city, "Brooksville");
    assert_eq!(report.county.as_deref(), Some("Blount"));
    assert_eq!(report.state.as_deref(), Some("AL"));
    assert_eq!(report.source.as_deref(), Some("Emergency Mngr"));
}

#[test]
fn parses_real_ptsd48_and_pfwf38_fixtures() {
    let ptsd48 = include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48.txt");
    let bulletin =
        parse_spc_outlook_bulletin(ptsd48, Some("PTSD48")).expect("PTSD48 fixture should parse");
    assert_eq!(bulletin.days[0].outlooks.len(), 1);
    assert!(bulletin.days[1].outlooks.is_empty());
    assert!(bulletin.days[2].outlooks.is_empty());
    assert_eq!(
        bulletin.days[0].outlooks[0].polygons[0].points[0],
        (42.96, -96.11)
    );

    let crosses =
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_crosses.txt");
    let crossed = parse_spc_outlook_bulletin(crosses, Some("PTSD48"))
        .expect("PTSD48 crosses fixture should parse");
    assert_eq!(crossed.days[0].outlooks.len(), 1);
    assert_eq!(crossed.days[1].outlooks.len(), 1);
    assert!(crossed.days[2].outlooks.is_empty());

    let pfwf38 = include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PFWF38.txt");
    let fire =
        parse_spc_outlook_bulletin(pfwf38, Some("PFWF38")).expect("PFWF38 fixture should parse");
    assert_eq!(fire.days[0].outlooks.len(), 1);
    assert_eq!(fire.days[1].outlooks.len(), 1);
    assert_eq!(fire.days[2].outlooks.len(), 1);
    assert_eq!(fire.days[3].outlooks.len(), 1);
    assert!(fire.days[4].outlooks.is_empty());
    assert_eq!(
        fire.days[0].outlooks[0].polygons[0].points[0],
        (34.17, -107.66)
    );

    let legacy =
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_pre2015.txt");
    let legacy = parse_spc_outlook_bulletin(legacy, Some("PTSD48")).expect("legacy PTSD48 parses");
    assert_eq!(legacy.days[0].outlooks.len(), 1);
    assert_eq!(legacy.days[1].outlooks.len(), 1);
    assert!(legacy.days[2].outlooks.is_empty());
    assert_eq!(
        legacy.days[0].outlooks[0].polygons[0].points[0],
        (29.61, -89.78)
    );

    let nullgeom =
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_nullgeom.txt");
    let nullgeom =
        parse_spc_outlook_bulletin(nullgeom, Some("PTSD48")).expect("nullgeom PTSD48 parses");
    assert_eq!(nullgeom.days[0].outlooks.len(), 1);
    assert!(!nullgeom.days[0].outlooks[0].boundary_closures.is_empty());

    let day1 = parse_spc_outlook_bulletin(
        include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY1_190907.txt"),
        Some("PTSDY1"),
    )
    .unwrap();
    let washington = day1.days[0]
        .outlooks
        .iter()
        .find(|a| a.threshold == "MRGL" && !a.boundary_closures.is_empty())
        .unwrap();
    let ring = &washington.polygons[0].points;
    assert!(emwin_parser::point_in_polygon(
        emwin_parser::GeoPoint {
            lat: 48.0,
            lon: -120.5
        },
        ring
    ));
    assert!(!emwin_parser::point_in_polygon(
        emwin_parser::GeoPoint {
            lat: 44.0,
            lon: -93.0
        },
        ring
    ));

    let month = include_str!("fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY2_month.txt");
    let month =
        parse_spc_outlook_bulletin(month, Some("PTSDY2")).expect("month-rollover PTSDY2 parses");
    assert!(
        month.days[0]
            .outlooks
            .iter()
            .any(|area| area.threshold == "SIGN" && !area.polygons.is_empty())
    );
    assert_eq!(
        month.days[0].valid_from.unwrap().to_rfc3339(),
        "2019-05-01T12:00:00+00:00"
    );
    assert_eq!(
        month.days[0].valid_to.unwrap().to_rfc3339(),
        "2019-05-02T12:00:00+00:00"
    );
}

#[test]
fn parses_guam_eastern_longitudes_from_office_hint_and_fixture() {
    let fixture = include_str!("fixtures/products/generic/flash_flood_warning/FFW-FFWGUM.txt");
    let (polygons, issues) = parse_latlon_polygons_with_issues(fixture);
    assert!(issues.is_empty(), "issues={issues:?}");
    assert_eq!(polygons.len(), 1);
    assert_eq!(polygons[0].points[0], (15.16, 145.80));
    assert_eq!(polygons[0].points[1], (15.16, 145.74));
    assert_eq!(polygons[0].points.first(), polygons[0].points.last());

    let polygons = parse_latlon_polygons(fixture);
    assert_eq!(polygons.len(), 1);
    assert_eq!(polygons[0].points[0], (15.16, 145.80));
}
