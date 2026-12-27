//! Map only surviving counties. The national outline is not a replacement for known area coverage.
mod common;

use common::{
    build_vtec_metadata, cleanup_rows, connect_test_sink, persist_metadata, utc_timestamp,
};
use emwin_db::build_completed_file_metadata;
use emwin_service::{SituationBounds, SituationLayer, SituationLayerQuery, SourceKind};
use serde_json::json;

fn watches(at: u64, bounds: Option<SituationBounds>) -> SituationLayerQuery {
    SituationLayerQuery::new(
        SituationLayer::Watches,
        utc_timestamp(at),
        None,
        None,
        None,
        bounds,
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn real_watch_maps_continued_counties_without_cancelled_areas() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let name = "WCNDMX.TXT";
    cleanup_rows(&sink, &[name], &[]).await;
    let at = 1401850440;
    let id=persist_metadata(&sink, build_completed_file_metadata(name,at,SourceKind::Qbt,
        include_bytes!("../../emwin-parser/tests/fixtures/products/generic/watch_county_notification/WCN-WCN.txt"))).await;
    let features = sink.list_situation_layer(watches(at, None)).await.unwrap();
    let feature = features.iter().find(|f| f.product_id == id).unwrap();
    assert_eq!(
        feature.weather["geometry_sources"],
        json!(["administrative"])
    );
    let areas = feature.weather["areas"].as_array().unwrap();
    assert_eq!(areas.len(), 12);
    assert_eq!(areas[0]["ugc_code"], "IAC003");
    assert!(
        areas
            .iter()
            .all(|a| a["action"] == "CON" && a["boundary_edition"] == "2026-04-16")
    );
    for (lon, lat, active) in [(-94.68, 40.99, true), (-94.47, 41.33, false)] {
        let bbox = SituationBounds::parse(Some(lon), Some(lat), Some(lon + 0.01), Some(lat + 0.01))
            .unwrap();
        let viewport = sink.list_situation_layer(watches(at, bbox)).await.unwrap();
        assert_eq!(viewport.iter().any(|f| f.product_id == id), active);
    }
    cleanup_rows(&sink, &[name], &[]).await;
}

#[tokio::test]
async fn national_watch_context_requires_type_validity_and_no_later_cancellation() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "SAW2.TXT",
        "WCNCTP.TXT",
        "CANSAW2.TXT",
        "WCN-NO-BOUNDARY.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let at = 1753465500;
    let saw=persist_metadata(&sink,build_completed_file_metadata(names[0],at-300,SourceKind::Qbt,
        include_bytes!("../../emwin-parser/tests/fixtures/products/specialized/saw/202507251740-KWNS-WWUS30-SAW2.txt"))).await;
    let event = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            at,
            "PAC071-260100-",
            &["/O.NEW.KCTP.SV.A.0542.250725T1745Z-250726T0100Z/".into()],
        ),
    )
    .await;
    persist_metadata(&sink,build_completed_file_metadata(names[2],at+60,SourceKind::Qbt,
        b"000\nWWUS30 KWNS 251746\nSAW2\n\nSPC AWW 251746\nWW 542 SEVERE THUNDERSTORM CANCELLED\n")).await;
    // This event has no matching boundary. Only the national outline can locate it.
    let unknown = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[3],
            at,
            "PAC999-260100-",
            &["/O.NEW.KPHI.SV.A.0542.250725T1745Z-250726T0100Z/".into()],
        ),
    )
    .await;
    for (cutoff, expected) in [(at, json!(saw)), (at + 60, json!(null))] {
        let features = sink
            .list_situation_layer(watches(cutoff, None))
            .await
            .unwrap();
        let outline = features.iter().find(|f| f.product_id == unknown);
        if cutoff == at {
            let fallback = outline.expect("matching SAW watch geometry");
            assert_eq!(fallback.weather["watch_product_id"], saw);
            assert_eq!(
                fallback.weather["geometry_sources"],
                json!(["approximate_watch"])
            );
            assert_eq!(fallback.geometry["type"], "Polygon");
            assert_eq!(
                fallback.geometry["coordinates"][0][0],
                json!([-70.82, 41.08])
            );
        } else {
            assert!(outline.is_none());
        }
        let feature = features.iter().find(|f| f.product_id == event).unwrap();
        assert_eq!(feature.weather["watch_product_id"], expected);
        assert_eq!(
            feature.weather["geometry_sources"],
            json!(["administrative"])
        );
    }
    cleanup_rows(&sink, &names, &[]).await;
}
