//! Equal-time CAP and text deliveries must not erase measurements or mix unrelated areas.
mod common;
use common::{
    build_vtec_metadata, cleanup_rows, connect_test_sink, persist_metadata, utc_timestamp,
    vtec_line,
};
use emwin_service::{SituationLayer, SituationLayerQuery};

#[tokio::test]
async fn only_equivalent_active_segments_supply_missing_cap_measurements() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "PAIR1.TXT",
        "PAIR2.TXT",
        "PAIR3.TXT",
        "PAIR4.TXT",
        "PAIR5.TXT",
        "CAPOAX.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let time = 1741179600;
    let mut ids = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let action = if i == 3 { "CON" } else { "NEW" };
        let ugc = if i != 2 {
            "NEC001-003-051800-"
        } else {
            "NEC001-051800-"
        };
        if i == 5 {
            let cap = include_str!(
                "../../emwin-parser/tests/fixtures/products/generic/cap_xml/CAPMOB.TXT"
            )
            .replace("CAPMOB", "CAPOAX")
            .replace(
                "/O.CON.KMOB.RP.S.0008.000000T0000Z-260317T0000Z/",
                &vtec_line('O', action, 8579, "250305T1200Z", "250305T1800Z"),
            );
            let (before, rest) = cap.split_once("<area>").unwrap();
            let (_, after) = rest.split_once("</area>").unwrap();
            let cap = format!(
                "{before}<area><areaDesc>Test</areaDesc><geocode><valueName>UGC</valueName><value>NEC003</value></geocode><geocode><valueName>UGC</valueName><value>NEC001</value></geocode></area>{after}"
            );
            ids.push(
                persist_metadata(
                    &sink,
                    emwin_db::build_completed_file_metadata(
                        name,
                        time,
                        emwin_service::SourceKind::Qbt,
                        cap.as_bytes(),
                    ),
                )
                .await,
            );
            continue;
        }
        let id = persist_metadata(
            &sink,
            build_vtec_metadata(
                name,
                if i == 0 { time - 1 } else { time },
                ugc,
                &[vtec_line('O', action, 8579, "250305T1200Z", "250305T1800Z")],
            ),
        )
        .await;
        ids.push(id);
    }
    let read = || async {
        let rows = sink
            .list_situation_layer(
                SituationLayerQuery::new(
                    SituationLayer::Warnings,
                    utc_timestamp(time),
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap(),
            )
            .await
            .unwrap();
        rows.into_iter()
            .find(|row| row.incident.as_ref().is_some_and(|key| key.etn == 8579))
            .unwrap()
            .weather["measurements"]
            .clone()
    };
    for i in [0, 2, 3, 1, 4, 5] {
        sqlx::query("INSERT INTO product_wind_hail(product_id,segment_index,entry_index,kind,numeric_value,units)
 SELECT product_id,segment_index,0,'max_wind_gust',49,'KTS' FROM product_vtec WHERE product_id=$1")
 .bind(ids[i]).execute(&sink.pool()).await.unwrap();
        let result = read().await;
        if matches!(i, 0 | 2 | 3) {
            assert!(result.is_null());
        } else {
            assert_eq!(result[0]["product_id"], ids[i]);
            assert_eq!(result[0]["value"], 49);
            assert_eq!(result.as_array().unwrap().len(), 1);
        }
    }
    sqlx::query("INSERT INTO product_wind_hail(product_id,segment_index,entry_index,kind,numeric_value,units) SELECT product_id,segment_index,1,'max_hail_size',1,'IN' FROM product_vtec WHERE product_id=$1").bind(ids[4]).execute(&sink.pool()).await.unwrap();
    let both = read().await;
    assert_eq!(both.as_array().unwrap().len(), 2);
    assert_eq!(both[0]["product_id"], ids[5]);
    assert_eq!(both[1]["product_id"], ids[4]);
    assert_eq!(both[1]["kind"], "max_hail_size");
    cleanup_rows(&sink, &names, &[]).await;
}
