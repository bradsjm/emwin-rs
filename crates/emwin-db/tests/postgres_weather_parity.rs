//! One fixture and one expectation per query, shared across the live, delayed and SQL paths.
//! Query by filename as well so unrelated products cannot satisfy a positive assertion.
mod common;
use common::{cleanup_rows, connect_test_sink, persist_metadata};
use emwin_db::build_completed_file_metadata;
use emwin_service::{
    FileEventFilter, FileFilterInput, FilterFactsV1, ProductListQuery, SourceKind,
};

const CASES: [(&str, &[u8], u64); 9] = [
    (
        "FWLHNX.TXT",
        b"777\nFNUS86 KHNX 280611\nFWLHNX\nECC019-290015-\nMARIPOSA-\n",
        1798438260,
    ),
    (
        "SIGC.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/wmo/sigmet_bulletin/SIGC_line.txt"
        ),
        1773552900,
    ),
    (
        "SMWMFL.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/generic/special_marine_warning/SMWMFL.txt"
        ),
        1490319420,
    ),
    (
        "SVSCTPPA.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/generic/severe_weather_statement/SVSCTPPA.TXT"
        ),
        1773262080,
    ),
    (
        "CAPWBC.TXT",
        include_bytes!("../../emwin-parser/tests/fixtures/products/generic/cap_xml/CAPWBC.TXT"),
        1773626262,
    ),
    (
        "LSRBMX.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/specialized/lsr/202603100015-KBMX-NWUS54-LSRBMX.txt"
        ),
        1773101700,
    ),
    (
        "PTSDY1.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/specialized/spc_outlook/202603071300-KWNS-WUUS01-PTSDY1.txt"
        ),
        1772888400,
    ),
    (
        "SPSBMX.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/generic/special_weather_statement/SPS-SPSBMX_IBW3.txt"
        ),
        1773101700,
    ),
    (
        "FLWSHVLA.TXT",
        include_bytes!(
            "../../emwin-parser/tests/fixtures/products/generic/flood_warning/FLWSHVLA.TXT"
        ),
        1773257880,
    ),
];

#[tokio::test]
async fn scopes_agree_before_and_after_snapshot_and_persistence() {
    let sink = connect_test_sink().await;
    let names = CASES.map(|c| c.0);
    if let Some(s) = &sink {
        cleanup_rows(s, &names, &[]).await;
    }
    for (filename, bytes, at) in CASES {
        let metadata = build_completed_file_metadata(filename, at, SourceKind::Qbt, bytes);
        let snapshot: FilterFactsV1 =
            serde_json::from_value(serde_json::to_value(FilterFactsV1::from(&metadata)).unwrap())
                .unwrap();
        if let Some(s) = &sink {
            persist_metadata(s, metadata.clone()).await;
        }
        macro_rules! verify {
            ($expected:expr,$($field:ident:$value:expr),+)=>{{
                let filter=FileEventFilter::try_from_input(&FileFilterInput{$($field:Some($value.into()),)+..Default::default()}).unwrap();
                assert_eq!(filter.matches_metadata(&metadata),$expected,"live: {filename} {filter:?}");
                assert_eq!(filter.matches_facts(&snapshot),$expected,"delayed: {filename} {filter:?}");
                if let Some(s)=&sink {
                    let page=s.list_archived_products(ProductListQuery{filename:Some(filename.into()),$($field:Some($value.into()),)+..Default::default()}).await.unwrap();
                    assert_eq!(!page.items.is_empty(),$expected,"SQL: {filename} {filter:?}");
                }
            }};
        }
        match filename {
            "FWLHNX.TXT" => {
                verify!(false,state:"EC");
                verify!(false,county:"ECC019");
                assert!(
                    FileEventFilter::try_from_input(&FileFilterInput {
                        has_ugc: Some("true".into()),
                        ..Default::default()
                    })
                    .unwrap()
                    .matches_facts(&snapshot)
                );
                if let Some(s) = &sink {
                    let page = s
                        .list_archived_products(ProductListQuery {
                            filename: Some(filename.into()),
                            has_ugc: Some(true),
                            ..Default::default()
                        })
                        .await
                        .unwrap();
                    assert_eq!(page.items.len(), 1);
                }
            }
            "SIGC.TXT" => {
                verify!(true,lat:43.9,lon:-93.55);
                verify!(false,lat:43.9,lon:-91.0);
                verify!(true,min_lat:43.8,max_lat:44.0,min_lon:-93.8,max_lon:-93.5);
                verify!(false,min_lat:43.8,max_lat:44.0,min_lon:-92.5,max_lon:-92.1);
            }
            "SMWMFL.TXT" => {
                verify!(true,marine_zone:"AMZ630",vtec_action:"NEW");
                verify!(false,zone:"AMZ630");
            }
            "SVSCTPPA.TXT" => {
                verify!(true,county:"PAC013",vtec_action:"CAN",transmission:"operational");
                verify!(false,county:"PAC013",vtec_action:"CON");
                verify!(true,county:"PAC061",vtec_action:"CON",min_wind_mph:60.0);
                verify!(false,county:"PAC013",min_wind_mph:60.0);
                verify!(false,min_hail_inches:0.75);
                verify!(false,wind_hail_kind:"wind_threat",min_wind_mph:50.0);
                verify!(false,county:"PAC061",transmission:"test");
            }
            "CAPWBC.TXT" => {
                verify!(true,county:"MDC031",transmission:"test");
                verify!(false,county:"MDC031",transmission:"operational");
            }
            "LSRBMX.TXT" => {
                verify!(true,state:"AL",lat:34.18,lon:-86.47);
                verify!(false,state:"GA",lat:34.18,lon:-86.47);
            }
            "PTSDY1.TXT" => {
                verify!(true,min_lat:48.4,max_lat:49.1,min_lon:-120.0,max_lon:-119.0);
                verify!(false,min_lat:48.4,max_lat:49.1,min_lon:-20.0,max_lon:-19.0);
            }
            "SPSBMX.TXT" => {
                verify!(true,min_wind_mph:50.0);
                verify!(false,min_wind_mph:51.0);
            }
            "FLWSHVLA.TXT" => {
                verify!(true,hvtec_nwslid:"DIBT2",hvtec_severity:"minor",hvtec_cause:"excessive_rainfall",hvtec_record:"no_record");
                verify!(false,hvtec_severity:"major");
                verify!(false,hvtec_cause:"snowmelt");
                verify!(false,hvtec_record:"near_record");
            }
            _ => unreachable!(),
        }
    }
    if let Some(s) = &sink {
        cleanup_rows(s, &names, &[]).await;
    }
}
