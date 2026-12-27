//! Real parsed bulletin artifacts must persist geometry for the situation layer queries.
//! The fixtures cover report points, discussion polygons and outlook polygons. ERO fixtures
//! expose only location tokens, so only an explicitly stored polygon may appear in map results.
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
    let end = 1741180000;
    let query = |layer, start, bounds| {
        SituationLayerQuery::new(
            layer,
            utc_timestamp(end),
            None,
            Some(utc_timestamp(start)),
            None,
            bounds,
            None,
        )
        .unwrap()
    };
    for (name, (fixture, layer, family)) in names.into_iter().zip([
        (LSR_FIXTURE, SituationLayer::Lsr, "lsr_bulletin"),
        (MCD_FIXTURE, SituationLayer::Mcd, "mcd_bulletin"),
        (ERO_FIXTURE, SituationLayer::Ero, "ero_bulletin"),
        (
            SPC_FIXTURE,
            SituationLayer::SpcOutlook,
            "spc_outlook_bulletin",
        ),
    ]) {
        let metadata = build_completed_file_metadata(name, end, SourceKind::Qbt, fixture);
        assert_eq!(metadata.product.family, Some(family), "{name}");
        assert!(metadata.product.parsed.is_some(), "{name}");
        let id = persist_metadata(&sink, metadata).await;
        if layer == SituationLayer::Ero {
            assert!(
                sink.list_situation_layer(query(layer, end - 1, None))
                    .await
                    .unwrap()
                    .is_empty()
            );
            sqlx::query(
                "INSERT INTO product_polygons(product_id,polygon_index,polygon_wkt,polygon_geom)
                SELECT $1,0,ST_AsText(g),g FROM ST_MakeEnvelope(-97,36,-96,37,4326) g",
            )
            .bind(id)
            .execute(&sink.pool())
            .await
            .unwrap();
        }
        let features = sink
            .list_situation_layer(query(layer, end - 1, None))
            .await
            .unwrap();
        assert!(!features.is_empty(), "{name}");
        for row in &features {
            assert_eq!(row.product_id, id);
            assert!(row.incident.is_none());
            assert_eq!(row.family.as_deref(), Some(family));
            assert_eq!(row.source_timestamp_utc, end as i64);
            assert!(row.id.starts_with(family));
            if layer == SituationLayer::Lsr {
                assert_eq!(row.geometry["coordinates"], json!([-86.47, 34.18]));
            } else {
                assert_eq!(row.geometry["type"], "Polygon");
                let ring = row.geometry["coordinates"][0].as_array().unwrap();
                assert!(ring.len() >= 4);
                assert_eq!(ring.first(), ring.last());
            }
        }
        let far = SituationBounds::parse(Some(10.), Some(-80.), Some(11.), Some(-79.)).unwrap();
        assert!(
            sink.list_situation_layer(query(layer, end - 1, far))
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            sink.list_situation_layer(
                SituationLayerQuery::new(
                    layer,
                    utc_timestamp(end + 1),
                    None,
                    Some(utc_timestamp(end)),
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
