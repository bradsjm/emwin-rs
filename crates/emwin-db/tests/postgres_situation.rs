//! Real parsed bulletin artifacts must persist geometry for the situation layer queries.
//! Every layer must originate from the parser, without manual geometry inserts.
mod common;

use common::{cleanup_rows, connect_test_sink, persist_metadata, utc_timestamp};
use emwin_db::build_completed_file_metadata;
use emwin_service::{SituationBounds, SituationLayer, SituationLayerQuery, SourceKind};
use serde_json::json;

const LSR_FIXTURE: &[u8] = include_bytes!(
    "../../emwin-parser/tests/fixtures/products/specialized/lsr/202603100015-KBMX-NWUS54-LSRBMX.txt"
);
const MCD_FIXTURE: &[u8] = include_bytes!(
    "../../emwin-parser/tests/fixtures/products/specialized/mcd/202603120208-KWNS-ACUS11-SWOMCD.txt"
);
const ERO_FIXTURE: &[u8] =
    include_bytes!("../../emwin-parser/tests/fixtures/products/specialized/ero/ERO-RBG94E.txt");
const SPC_FIXTURE: &[u8] = include_bytes!(
    "../../emwin-parser/tests/fixtures/products/specialized/spc_outlook/202603071300-KWNS-WUUS01-PTSDY1.txt"
);

#[tokio::test]
async fn situation_layers_use_real_parsed_bulletin_geometry() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "SIT-LSRBMX.TXT",
        "SIT-SWOMCD.TXT",
        "SIT-RBG94E.TXT",
        "SIT-PTSDY1.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    for (name, (fixture, layer, family, end)) in names.into_iter().zip([
        (LSR_FIXTURE, SituationLayer::Lsr, "lsr_bulletin", 1773101700),
        (MCD_FIXTURE, SituationLayer::Mcd, "mcd_bulletin", 1374804480),
        (ERO_FIXTURE, SituationLayer::Ero, "ero_bulletin", 1626213360),
        (
            SPC_FIXTURE,
            SituationLayer::SpcOutlook,
            "spc_outlook_bulletin",
            1772888400,
        ),
    ]) {
        let query = |bounds| {
            SituationLayerQuery::new(layer, utc_timestamp(end), None, None, None, bounds, None)
                .unwrap()
        };
        let metadata = build_completed_file_metadata(name, end, SourceKind::Qbt, fixture);
        assert_eq!(metadata.product.family, Some(family), "{name}");
        assert!(metadata.product.parsed.is_some(), "{name}");
        let id = persist_metadata(&sink, metadata).await;
        let features = sink.list_situation_layer(query(None)).await.unwrap();
        assert!(!features.is_empty(), "{name}");
        for row in &features {
            assert_eq!(row.product_id, id);
            assert!(row.incident.is_none());
            assert_eq!(row.family.as_deref(), Some(family));
            assert_eq!(row.source_timestamp_utc, end as i64);
            assert!(row.id.starts_with(family));
            if layer == SituationLayer::Lsr {
                assert_eq!(row.geometry["coordinates"], json!([-86.47, 34.18]));
                assert_eq!(row.weather["observed_at"], "2026-03-09T23:50:00+00:00");
                assert_eq!(row.weather["state"], "AL");
            } else {
                assert_eq!(row.geometry["type"], "Polygon");
                let ring = row.geometry["coordinates"][0].as_array().unwrap();
                assert!(row.weather["valid_to"].is_string(), "{name}");
                if layer == SituationLayer::SpcOutlook {
                    assert_eq!(row.weather["day"], 1);
                    assert_eq!(row.weather["threshold"], "MRGL");
                    assert!(ring.iter().all(|p| p[0].as_f64().unwrap() < -119.0));
                }
                if layer == SituationLayer::Ero {
                    assert_eq!(row.weather["geometry_sources"], json!(["station_boundary"]));
                    assert!(row.weather["category"].is_string());
                }
                assert!(ring.len() >= 4);
                assert_eq!(ring.first(), ring.last());
            }
        }
        if layer == SituationLayer::SpcOutlook {
            let future = utc_timestamp(end + 3600);
            let before = query(None).with_valid_at(Some(future)).unwrap();
            assert_eq!(sink.list_situation_layer(before).await.unwrap().len(), 1);
            let expired = query(None)
                .with_valid_at(Some(utc_timestamp(end + 86400)))
                .unwrap();
            assert!(sink.list_situation_layer(expired).await.unwrap().is_empty());
            // The newer issuance is an empty categorical outlook, not a missing record.
            let revised=b"000\nWUUS01 KWNS 071330\nPTSDY1\nDAY 1 CONVECTIVE OUTLOOK AREAL OUTLINE\nVALID TIME 071330Z - 081200Z\n\n... CATEGORICAL ...\n\n&&\n";
            let revision =
                build_completed_file_metadata(name, end + 1800, SourceKind::Qbt, revised);
            assert!(revision.product.parsed.is_some());
            persist_metadata(&sink, revision).await;
            let after = SituationLayerQuery {
                end: utc_timestamp(end + 1800),
                ..before
            };
            assert!(sink.list_situation_layer(after).await.unwrap().is_empty());
            assert_eq!(sink.list_situation_layer(before).await.unwrap().len(), 1);
        }
        let far = SituationBounds::parse(Some(10.), Some(-80.), Some(11.), Some(-79.)).unwrap();
        assert!(
            sink.list_situation_layer(query(far))
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            sink.list_situation_layer(
                SituationLayerQuery::new(
                    layer,
                    utc_timestamp(end - 1),
                    None,
                    Some(utc_timestamp(end - 3600)),
                    None,
                    None,
                    None
                )
                .unwrap()
            )
            .await
            .unwrap()
            .is_empty()
        );
    }
    cleanup_rows(&sink, &names, &[]).await;
}
