use emwin_parser::{ExtractionOutcome, ProductArtifact, ProductEnrichmentSource, enrich_product};

#[test]
fn taf_fixture_keeps_fm_minute_precision_and_complete_reports() {
    let result = enrich_product(
        "TAFHPN.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAFHPN.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("TAFHPN artifact");
    assert_eq!(taf.groups[0].valid_from.as_deref(), Some("201030"));
    assert!(result.issues.is_empty());

    let result = enrich_product(
        "TAF_collective.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAF_collective.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("TAF collective artifact");
    assert_eq!(taf.reports.len(), 2);
    assert_eq!(taf.station, "PAGK");
    assert_eq!(taf.reports[1].station, "PAKN");
    assert_eq!(taf.valid_from.as_deref(), Some("0619"));
    assert_eq!(taf.valid_to.as_deref(), Some("0718"));
    assert_eq!(taf.groups[0].valid_from.as_deref(), Some("0619"));
    assert_eq!(taf.groups[0].valid_to.as_deref(), Some("0704"));
    assert_eq!(taf.groups[1].valid_from.as_deref(), Some("070400"));

    let result = enrich_product(
        "TAF_EGRR.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAF_EGRR.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("TAF EGRR artifact");
    assert_eq!(taf.reports.len(), 8);
    assert_eq!(
        taf.reports
            .iter()
            .map(|report| report.station.as_str())
            .collect::<Vec<_>>(),
        [
            "EGDG", "EGOV", "EGQL", "EGQS", "EGUM", "EGUW", "EGXE", "EGXW"
        ]
    );

    let result = enrich_product(
        "TAFTPP.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAFTPP.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("TAF TPP artifact");
    assert_eq!(taf.reports.len(), 7);
    assert_eq!(taf.reports[2].station, "TGPY");
    assert!(taf.reports[2..].iter().all(|report| report.nil));
}

#[test]
fn taf_fixture_resolves_legacy_alaska_groups() {
    let result = enrich_product(
        "TAFAGS.txt",
        include_bytes!("fixtures/products/wmo/taf_bulletin/TAFAGS.txt"),
    );
    let taf = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_taf)
        .expect("TAFAGS artifact");
    assert_eq!(taf.valid_from.as_deref(), Some("0106"));
    assert_eq!(taf.valid_to.as_deref(), Some("0206"));
    assert_eq!(taf.groups.len(), 4);
    assert_eq!(taf.groups[0].valid_from.as_deref(), Some("0108"));
    assert_eq!(taf.groups[0].valid_to.as_deref(), Some("0112"));
    assert_eq!(taf.groups[3].valid_from.as_deref(), Some("020300"));
}

#[test]
fn collective_taf_reports_dropped_report_issue() {
    let cases: [(&str, &[u8], ProductEnrichmentSource); 2] = [
        (
            "FTXX01.TXT",
            &b"FTXX01 KWBC 281600\nTAF\nTTPP 281600Z 2818/2918 10005KT 8000 SCT016=\nTAF BAD=\nTAF TTCP 281600Z 2818/2918 10008KT 9999 FEW016=\n"[..],
            ProductEnrichmentSource::WmoBulletin,
        ),
        (
            "TAFHKY.TXT",
            &b"000 \nFTUS42 KGSP 281600\nTAFHKY\nTAF\nTTPP 281600Z 2818/2918 10005KT 8000 SCT016=\nTAF BAD=\nTAF TTCP 281600Z 2818/2918 10008KT 9999 FEW016=\n"[..],
            ProductEnrichmentSource::TextHeader,
        ),
    ];
    for (filename, body, expected_source) in cases {
        let result = enrich_product(filename, body);
        assert_eq!(result.source, expected_source, "{filename}");
        let taf = result
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_taf)
            .expect("TAF artifact");
        assert_eq!(taf.reports.len(), 2, "{filename}");
        assert_eq!(taf.reports[0].station, "TTPP", "{filename}");
        assert_eq!(taf.reports[1].station, "TTCP", "{filename}");
        let issues = result
            .issues
            .iter()
            .filter(|issue| issue.code == "invalid_taf_report")
            .collect::<Vec<_>>();
        assert_eq!(issues.len(), 1, "{filename}");
        assert_eq!(issues[0].kind, "taf_parse", "{filename}");
        assert_eq!(issues[0].line.as_deref(), Some("TAF BAD"), "{filename}");
        assert_eq!(
            result.extraction_quality().outcome,
            ExtractionOutcome::Partial,
            "{filename}"
        );
    }
}

#[test]
fn pirep_fixture_resolves_direct_coordinates_without_synthesizing_fixes() {
    let result = enrich_product(
        "PIREPS-latlonloc.txt",
        include_bytes!("fixtures/products/specialized/pirep/PIREPS-latlonloc.txt"),
    );
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_pirep)
        .expect("PIREP artifact");
    assert_eq!(bulletin.reports.len(), 3);
    assert!(
        bulletin
            .reports
            .iter()
            .all(|report| report.location.is_some())
    );
    let southern = bulletin.reports[2]
        .location
        .as_ref()
        .expect("southern hemisphere location");
    assert!(southern.lat < 0.0);
    assert!(southern.lon > 0.0);

    let result = enrich_product(
        "PIREPS-PRCUS.txt",
        include_bytes!("fixtures/products/specialized/pirep/PIREPS-PRCUS.txt"),
    );
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_pirep)
        .expect("PRCUS PIREP artifact");
    assert_eq!(
        bulletin.reports[1].location_raw.as_deref(),
        Some("GTF209006")
    );
    assert!(bulletin.reports[1].location.is_none());
}

#[test]
fn negative_convective_bulletin_requires_no_geometry() {
    for (id, number) in [("W", 33), ("C", 32)] {
        let text = format!(
            "000\nWSUS{number} KKCI 271855\nSIG{id}\nMKC{id} WST 271855\nCONVECTIVE SIGMET...NONE\n\nOUTLOOK VALID 272055-280055\nFROM TRV-PBI-EYW-TRV\n"
        );
        let product = emwin_parser::enrich_product(&format!("SIG{id}.TXT"), text.as_bytes());
        assert!(product.issues.is_empty(), "{:?}", product.issues);
        let quality = product.extraction_quality();
        assert_eq!(quality.required_geometry, 0);
        assert_eq!(quality.outcome, emwin_parser::ExtractionOutcome::Parsed);
        let sections = &product
            .parsed
            .as_ref()
            .unwrap()
            .as_sigmet()
            .unwrap()
            .sections;
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, "none");
        assert_eq!(sections[0].raw, "CONVECTIVE SIGMET...NONE");
        assert!(!sections[0].is_cancellation && sections[0].geometry.is_none());
    }
}

#[test]
fn legacy_domestic_aviation_references_resolve_in_complete_chains() {
    for (filename, bytes, expected) in [
        (
            "SIGE.txt",
            include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGE.txt").as_slice(),
            6,
        ),
        (
            "SIGE3.txt",
            include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGE3.txt").as_slice(),
            1,
        ),
        (
            "SIGC.txt",
            include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGC.txt").as_slice(),
            2,
        ),
    ] {
        let p = enrich_product(filename, bytes);
        let s = &p.parsed.as_ref().unwrap().as_sigmet().unwrap().sections;
        assert_eq!(s.len(), expected);
        assert!(s.iter().all(|x| x.geometry.is_some()), "{filename}");
        if filename == "SIGC.txt" {
            let (lat, lon) = s[1].geometry.as_ref().unwrap().points[0];
            assert!((lat - 30.48).abs() < 0.02 && (lon + 91.30).abs() < 0.02);
        }
    }
}

#[test]
fn sigmet_fixture_preserves_cancellation_header_and_explicit_geometry() {
    let result = enrich_product(
        "SIGA0A.txt",
        include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGA0A.txt"),
    );
    assert!(result.issues.is_empty());
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_sigmet)
        .expect("SIGMET artifact");
    let section = &bulletin.sections[0];
    assert_eq!(section.origin.as_deref(), Some("KZNY"));
    assert_eq!(section.series.as_deref(), Some("ALFA"));
    assert_eq!(section.identifier.as_deref(), Some("4"));
    assert_eq!(section.valid_from.as_deref(), Some("111915"));
    assert_eq!(section.valid_to.as_deref(), Some("112315"));
    assert_eq!(
        section
            .geometry
            .as_ref()
            .expect("explicit polygon")
            .points
            .len(),
        4
    );

    let result = enrich_product(
        "SIGA0B.txt",
        include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGA0B.txt"),
    );
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_sigmet)
        .expect("SIGMET cancellation artifact");
    let section = &bulletin.sections[0];
    assert!(section.is_cancellation);
    assert_eq!(section.series.as_deref(), Some("BRAVO"));
    assert_eq!(section.identifier.as_deref(), Some("3"));
    assert_eq!(section.valid_from.as_deref(), Some("111915"));
    assert_eq!(section.valid_to.as_deref(), Some("111930"));

    let result = enrich_product(
        "SIGP0A_line.txt",
        include_bytes!("fixtures/products/wmo/sigmet_bulletin/SIGP0A_line.txt"),
    );
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_sigmet)
        .expect("SIGMET line artifact");
    assert!(bulletin.sections[0].geometry.is_none());
}

#[test]
fn hml_fixture_preserves_every_document_and_aamc1_tide_height() {
    let result = enrich_product(
        "202603100002-KMTR-SRUS56-HMLMTR.txt",
        include_bytes!("fixtures/products/specialized/hml/202603100002-KMTR-SRUS56-HMLMTR.txt"),
    );
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_hml)
        .expect("HML artifact");
    assert_eq!(bulletin.documents.len(), 211);
    let row_count = bulletin
        .documents
        .iter()
        .flat_map(|document| document.observed.iter().chain(document.forecast.iter()))
        .map(|series| series.rows.len())
        .sum::<usize>();
    assert_eq!(row_count, 414);

    let aamc = bulletin
        .documents
        .iter()
        .find(|document| document.station_id == "AAMC1")
        .expect("AAMC1 station");
    assert_eq!(
        aamc.quality.as_deref(),
        Some("not manually quality-controlled")
    );
    assert_eq!(aamc.quality_trace.as_deref(), Some("observed"));
    let observed = aamc.observed.as_ref().expect("AAMC1 observed series");
    assert_eq!(observed.primary_name.as_deref(), Some("Tide Height"));
    assert_eq!(observed.primary_units.as_deref(), Some("ft"));
    assert_eq!(observed.secondary_name.as_deref(), Some("Flow"));
    assert_eq!(observed.secondary_units.as_deref(), Some("kcfs"));
    assert_eq!(observed.rows[0].valid, "2026-03-09T23:24:00-00:00");
    assert_eq!(observed.rows[0].primary, Some(4.22));
    assert_eq!(observed.rows[0].secondary, None);
}

#[test]
fn hml_enrichment_reports_rejected_document_and_row() {
    let body = concat!(
        "000 \nSRUS56 KMTR 100002\nHMLMTR\n",
        "<?xml version=\"1.0\"?><site id=\"BROKEN\"><observed><datum></site>",
        "<?xml version=\"1.0\"?>",
        "<site id=\"GOOD\"><observed primaryName=\"Stage\" primaryUnits=\"ft\">",
        "<datum><valid>2026-03-10T00:00:00Z</valid><primary>1.5</primary></datum>",
        "<datum><primary>2.0</primary></datum>",
        "</observed></site>"
    );
    let result = enrich_product("HMLMTR.TXT", body.as_bytes());

    assert_eq!(result.family, Some("hml_bulletin"));
    let bulletin = result
        .parsed
        .as_ref()
        .and_then(ProductArtifact::as_hml)
        .expect("HML artifact");
    assert_eq!(bulletin.documents.len(), 1);
    assert_eq!(bulletin.documents[0].station_id, "GOOD");
    let codes = result
        .issues
        .iter()
        .map(|issue| issue.code)
        .collect::<Vec<_>>();
    assert!(codes.contains(&"invalid_hml_document"));
    assert!(codes.contains(&"invalid_hml_row"));
}
