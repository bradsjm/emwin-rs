//! Incident area history must keep independent UGC area states and derive aggregate status,
//! validity and cleanup from surviving areas rather than the last VTEC row.
//! A single product-level status cannot detect partial cancellation, partial expiry or a
//! mixed segment bulletin; existing incident tests only use one UGC area per product.
mod common;

use chrono::{DateTime, Utc};
use common::*;
use emwin_db::{PostgresMetadataSink, build_completed_file_metadata};
use emwin_service::{IncidentKey, IncidentListQuery, SourceKind};
use sqlx::Row;

/// UGC expiry for PAC013 is 20:57 UTC, but VTEC validity for both segments ends at 21:15 UTC.
const SVSCTPPA: &str = include_str!(
    "../../emwin-parser/tests/fixtures/products/generic/severe_weather_statement/SVSCTPPA.TXT"
);

#[derive(Debug)]
struct AreaRow {
    product_id: i64,
    segment_index: Option<i32>,
    ugc_code: Option<String>,
    action: String,
    source_status: String,
    start_utc: Option<DateTime<Utc>>,
    end_utc: Option<DateTime<Utc>>,
}

async fn area_rows(sink: &PostgresMetadataSink, key: &IncidentKey) -> Vec<AreaRow> {
    sqlx::query(
        "SELECT product_id, segment_index, ugc_code, action, source_status, start_utc, end_utc
         FROM incident_area_history
         WHERE office=$1 AND phenomena=$2 AND significance=$3 AND etn=$4 AND event_year=$5
         ORDER BY source_timestamp_utc, product_id, segment_index NULLS FIRST, ugc_code NULLS FIRST",
    )
    .bind(&key.office)
    .bind(&key.phenomena)
    .bind(&key.significance)
    .bind(key.etn)
    .bind(key.event_year)
    .fetch_all(&sink.pool())
    .await
    .expect("area history query should succeed")
    .into_iter()
    .map(|row| AreaRow {
        product_id: row.get("product_id"),
        segment_index: row.get("segment_index"),
        ugc_code: row.get("ugc_code"),
        action: row.get("action"),
        source_status: row.get("source_status"),
        start_utc: row.get("start_utc"),
        end_utc: row.get("end_utc"),
    })
    .collect()
}

fn incident_key(
    office: &str,
    phenomena: &str,
    significance: &str,
    etn: i64,
    year: i32,
) -> IncidentKey {
    IncidentKey {
        office: office.to_string(),
        phenomena: phenomena.to_string(),
        significance: significance.to_string(),
        etn,
        event_year: year,
    }
}

#[tokio::test]
async fn elapsed_sibling_cannot_hide_terminal_cancellation() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = ["TERMINAL-A.TXT", "TERMINAL-B.TXT", "TERMINAL-C.TXT"];
    cleanup_rows(&sink, &names, &[]).await;
    let mut changes = sink.subscribe_incident_changes();
    let end = 1_741_197_600;
    for (i, (action, codes, time, until)) in [
        ("NEW", "NEC001>002-051800-", end - 3600, "250305T1900Z"),
        ("EXP", "NEC001-051800-", end - 540, "250305T1800Z"),
        ("CAN", "NEC002-051900-", end + 60, "250305T1900Z"),
    ]
    .into_iter()
    .enumerate()
    {
        persist_metadata(
            &sink,
            build_vtec_metadata(
                names[i],
                time,
                codes,
                &[vtec_line('O', action, 5304, "250305T1700Z", until)],
            ),
        )
        .await;
        let change = changes.try_recv().unwrap();
        if i == 2 {
            assert_eq!(change.incident.current_status, "cancelled");
            assert!(
                change
                    .change_facts_v1
                    .unwrap()
                    .reasons
                    .contains(&emwin_service::ChangeReason::Terminal)
            );
        }
    }
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn scheduled_expiration_is_inclusive_and_cleanup_is_once_only() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let mut events = sink.subscribe_incident_changes();
    let names = ["SCHEDULED.TXT", "NO-END.TXT", "ELAPSED.TXT"];
    cleanup_rows(&sink, &names, &[]).await;
    let end = 1_741_197_600;
    for (n, until) in ["250305T1800Z", "000000T0000Z", "250305T1700Z"]
        .into_iter()
        .enumerate()
    {
        let etn = 5300 + n as i64;
        let key = incident_key("KOAX", "FF", "W", etn, 2025);
        persist_metadata(
            &sink,
            build_vtec_metadata(
                names[n],
                end - 540,
                "NEC001-051751-",
                &[vtec_line('O', "EXP", etn, "000000T0000Z", until)],
            ),
        )
        .await;
        let first = serde_json::to_value(events.try_recv().unwrap()).unwrap();
        assert_eq!(first["action"], "created");
        assert_eq!(
            first["change_facts_v1"]["first_observation"],
            "expiration_announced"
        );
        assert_eq!(first["incident"]["latest_vtec_action"], "EXP");
        assert_eq!(
            first["incident"]["current_status"],
            if n == 0 { "active" } else { "expired" }
        );
        assert_eq!(
            sink.get_incident(&key)
                .await
                .unwrap()
                .unwrap()
                .current_status,
            "expired"
        );
        assert_eq!(
            area_rows(&sink, &key).await[0].source_status,
            if n == 0 { "active" } else { "expired" }
        );
        for at in [end - 540, end, end + 1] {
            let list = sink
                .list_incidents(IncidentListQuery {
                    active_at: Some(utc_timestamp(at)),
                    etn: Some(etn),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(list.items.len(), usize::from(n == 0 && at <= end));
            let map = sink
                .list_situation_layer(
                    emwin_service::SituationLayerQuery::new(
                        emwin_service::SituationLayer::Warnings,
                        utc_timestamp(at),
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
            assert_eq!(
                map.iter().any(|f| f.incident.as_ref() == Some(&key)),
                n == 0 && at <= end
            );
        }
    }
    assert_eq!(
        sink.expire_active_incidents(utc_timestamp(end))
            .await
            .unwrap()
            .expired_count,
        0
    );
    for expected in [1, 0] {
        assert_eq!(
            sink.expire_active_incidents(utc_timestamp(end + 1))
                .await
                .unwrap()
                .expired_count,
            expected
        );
    }
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn first_observation_uses_only_matching_operational_actions() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = ["FIRST-MIXED.TXT", "FOLLOWUP.TXT"];
    cleanup_rows(&sink, &names, &[]).await;
    let mut events = sink.subscribe_incident_changes();
    // Expansion is printed before the continuation. Neither a test nor a sibling is evidence of issuance.
    let code = |status, action, etn| vtec_line(status, action, etn, "000000T0000Z", "250305T1800Z");
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[0],
            1_741_176_000,
            "NEC001-051800-",
            &[
                code('O', "EXB", 5305),
                code('T', "NEW", 5305),
                code('O', "NEW", 5306),
                format!("\n$$\n\nNEC002-051800-\n{}", code('O', "CON", 5305)),
            ],
        ),
    )
    .await;
    for (etn, expected) in [(5305, "existing_updated"), (5306, "new_issuance")] {
        let event = events.try_recv().unwrap();
        assert_eq!(event.incident.etn, etn);
        let facts = serde_json::to_value(event.change_facts_v1).unwrap();
        assert_eq!(facts["first_observation"], expected);
    }
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            1_741_176_060,
            "NEC002-051800-",
            &[code('O', "CON", 5305)],
        ),
    )
    .await;
    let update = serde_json::to_value(events.try_recv().unwrap()).unwrap();
    assert_eq!(update["action"], "updated");
    assert_eq!(update["change_facts_v1"]["reasons"], serde_json::json!([]));
    assert!(update["change_facts_v1"].get("first_observation").is_none());
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn mixed_segment_statement_cancels_only_its_ugc_area() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    cleanup_rows(&sink, &["SVSCTPPA.TXT"], &[]).await;

    let product_id = persist_metadata(
        &sink,
        build_completed_file_metadata(
            "SVSCTPPA.TXT",
            1_773_262_080,
            SourceKind::Qbt,
            SVSCTPPA.as_bytes(),
        ),
    )
    .await;
    let key = incident_key("KCTP", "SV", "W", 9, 2026);
    let page = sink
        .list_incident_products(&key, Default::default())
        .await
        .unwrap();
    let changes = &page
        .items
        .iter()
        .find(|p| p.product_id == product_id)
        .unwrap()
        .area_changes;
    assert_eq!(changes.len(), 4);
    assert_eq!(changes[0].ugc_code.as_deref(), Some("PAC013"));
    assert_eq!(changes[0].action, "CAN");
    assert!(changes[1..].iter().all(|change| change.action == "CON"));
    let rows = area_rows(&sink, &key).await;
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter()
            .map(|row| (
                row.product_id,
                row.segment_index,
                row.ugc_code.as_deref(),
                row.action.as_str(),
                row.source_status.as_str(),
            ))
            .collect::<Vec<_>>(),
        vec![
            (product_id, Some(0), Some("PAC013"), "CAN", "cancelled"),
            (product_id, Some(1), Some("PAC061"), "CON", "active"),
            (product_id, Some(1), Some("PAC067"), "CON", "active"),
            (product_id, Some(1), Some("PAC087"), "CON", "active"),
        ]
    );
    let vtec_end = utc_timestamp(1_773_263_700);
    assert!(rows.iter().all(|row| row.start_utc.is_none()));
    assert!(rows.iter().all(|row| row.end_utc == Some(vtec_end)));

    let incident = sink
        .get_incident(&key)
        .await
        .expect("incident query should succeed")
        .expect("mixed statement should create the incident");
    assert_eq!(incident.current_status, "expired");
    let stored: String =
        sqlx::query_scalar("SELECT current_status FROM incidents WHERE latest_product_id=$1")
            .bind(incident.latest_product_id)
            .fetch_one(&sink.pool())
            .await
            .unwrap();
    assert_eq!(stored, "active");
    assert_eq!(incident.latest_vtec_action, "CON");
    assert_eq!(incident.end_utc, Some(vtec_end));

    cleanup_rows(&sink, &["SVSCTPPA.TXT"], &[]).await;
}

#[tokio::test]
async fn partial_cancellation_keeps_surviving_area_active_until_all_areas_end() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "AREA-PARTIAL-NEW.TXT",
        "AREA-PARTIAL-CAN.TXT",
        "AREA-UNSCOPED.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let base = 1_741_175_200;
    let etn = 4101;
    let new_id = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[0],
            base,
            "NEC001>002-051800-",
            &[vtec_line('O', "NEW", etn, "250305T1200Z", "250305T1800Z")],
        ),
    )
    .await;
    let cancel_id = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            base + 300,
            "NEC001-051800-",
            &[vtec_line('O', "CAN", etn, "250305T1200Z", "250305T1800Z")],
        ),
    )
    .await;
    let key = incident_key("KOAX", "FF", "W", etn, 2025);
    let rows = area_rows(&sink, &key).await;
    assert_eq!(
        rows.iter()
            .map(|row| (
                row.product_id,
                row.ugc_code.as_deref(),
                row.action.as_str(),
                row.source_status.as_str(),
            ))
            .collect::<Vec<_>>(),
        vec![
            (new_id, Some("NEC001"), "NEW", "active"),
            (new_id, Some("NEC002"), "NEW", "active"),
            (cancel_id, Some("NEC001"), "CAN", "cancelled"),
        ]
    );
    let incident = sink
        .get_incident(&key)
        .await
        .expect("incident query should succeed")
        .expect("surviving area should keep incident present");
    assert_eq!(incident.current_status, "expired");
    let stored: String =
        sqlx::query_scalar("SELECT current_status FROM incidents WHERE latest_product_id=$1")
            .bind(incident.latest_product_id)
            .fetch_one(&sink.pool())
            .await
            .unwrap();
    assert_eq!(stored, "active");
    assert_eq!(incident.latest_vtec_action, "CAN");
    assert_eq!(incident.end_utc, Some(utc_timestamp(1_741_197_600)));

    // A VTEC-only segment without UGC uses a separate NULL-UGC fallback row.
    let scoped_free_id = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[2],
            base,
            "",
            &[vtec_line(
                'O',
                "NEW",
                etn + 100,
                "250305T1200Z",
                "250305T1800Z",
            )],
        ),
    )
    .await;
    let fallback_key = incident_key("KOAX", "FF", "W", etn + 100, 2025);
    let fallback_rows = area_rows(&sink, &fallback_key).await;
    assert_eq!(fallback_rows.len(), 1);
    assert_eq!(fallback_rows[0].product_id, scoped_free_id);
    assert!(fallback_rows[0].ugc_code.is_none());
    assert_eq!(fallback_rows[0].source_status, "active");

    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn area_history_preserves_rollover_year_and_removed_product_cleanup() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "AREA-YEAR-NEW.TXT",
        "AREA-YEAR-CON.TXT",
        "AREA-YEAR-REUSE.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let etn = 6101;
    let etn_key = |year| incident_key("KOAX", "FF", "W", etn, year);
    let first = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[0],
            1_735_686_000,
            "NEC001-010300-",
            &[vtec_line('O', "NEW", etn, "241231T2300Z", "250101T0200Z")],
        ),
    )
    .await;
    let continuing = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            1_735_693_200,
            "NEC001-010300-",
            &[vtec_line('O', "CON", etn, "000000T0000Z", "250101T0300Z")],
        ),
    )
    .await;
    let reuse = persist_metadata(
        &sink,
        build_vtec_metadata(
            names[2],
            1_735_783_200,
            "NEC001-010300-",
            &[vtec_line('O', "NEW", etn, "250102T0200Z", "250102T0500Z")],
        ),
    )
    .await;

    let old_rows = area_rows(&sink, &etn_key(2024)).await;
    assert_eq!(
        old_rows
            .iter()
            .map(|row| (
                row.product_id,
                row.action.as_str(),
                row.source_status.as_str()
            ))
            .collect::<Vec<_>>(),
        vec![(first, "NEW", "active"), (continuing, "CON", "active")]
    );
    assert_eq!(old_rows[1].start_utc, None);
    assert_eq!(old_rows[1].end_utc, Some(utc_timestamp(1_735_700_400)));
    let new_rows = area_rows(&sink, &etn_key(2025)).await;
    assert_eq!(new_rows.len(), 1);
    assert_eq!(new_rows[0].product_id, reuse);
    assert_eq!(new_rows[0].source_status, "active");

    // Replaying the same product must leave area history unchanged.
    let reuse_metadata = build_vtec_metadata(
        names[2],
        1_735_783_200,
        "NEC001-010300-",
        &[vtec_line('O', "NEW", etn, "250102T0200Z", "250102T0500Z")],
    );
    assert_eq!(persist_metadata(&sink, reuse_metadata).await, reuse);
    assert_eq!(area_rows(&sink, &etn_key(2025)).await.len(), 1);

    // Replacing a product so its operational key is removed also removes its area history.
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            1_735_693_200,
            "NEC001-010300-",
            &[vtec_line('T', "CON", etn, "000000T0000Z", "250101T0300Z")],
        ),
    )
    .await;
    let remaining_old = area_rows(&sink, &etn_key(2024)).await;
    assert_eq!(
        remaining_old
            .iter()
            .map(|row| (row.product_id, row.action.as_str()))
            .collect::<Vec<_>>(),
        vec![(first, "NEW")]
    );
    assert_eq!(area_rows(&sink, &etn_key(2025)).await.len(), 1);

    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn partial_expiry_uses_remaining_active_areas_and_keeps_unknown_end_open() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "AREA-EXPIRY-NEW.TXT",
        "AREA-EXPIRY-CON.TXT",
        "AREA-EXPIRY-OPEN.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let base = 1_741_175_200;
    let etn = 5101;
    let open_etn = 5102;
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[0],
            base,
            "NEC001>002-051800-",
            &[vtec_line('O', "NEW", etn, "250305T1200Z", "250305T1800Z")],
        ),
    )
    .await;
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[1],
            base + 300,
            "NEC002-052000-",
            &[vtec_line('O', "CON", etn, "250305T1200Z", "250305T2000Z")],
        ),
    )
    .await;
    persist_metadata(
        &sink,
        build_vtec_metadata(
            names[2],
            base,
            "NEC001-051800-",
            &[vtec_line(
                'O',
                "NEW",
                open_etn,
                "250305T1200Z",
                "000000T0000Z",
            )],
        ),
    )
    .await;
    let key = incident_key("KOAX", "FF", "W", etn, 2025);
    let open_key = incident_key("KOAX", "FF", "W", open_etn, 2025);
    let incident = sink
        .get_incident(&key)
        .await
        .expect("incident query should succeed")
        .expect("incident should exist");
    assert_eq!(incident.end_utc, Some(utc_timestamp(1_741_204_800)));
    let open_incident = sink
        .get_incident(&open_key)
        .await
        .expect("open incident query should succeed")
        .expect("open incident should exist");
    assert_eq!(open_incident.end_utc, None);
    let open_rows = area_rows(&sink, &open_key).await;
    assert_eq!(open_rows.len(), 1);
    assert_eq!(open_rows[0].end_utc, None);

    let at_19 = sink
        .list_incidents(IncidentListQuery {
            office: Some("KOAX".to_string()),
            phenomena: Some("FF".to_string()),
            significance: Some("W".to_string()),
            etn: Some(etn),
            active_at: Some(utc_timestamp(1_741_201_200)),
            ..Default::default()
        })
        .await
        .expect("active_at query should succeed");
    assert_eq!(at_19.items.len(), 1);
    let at_21 = sink
        .list_incidents(IncidentListQuery {
            office: Some("KOAX".to_string()),
            phenomena: Some("FF".to_string()),
            significance: Some("W".to_string()),
            etn: Some(etn),
            active_at: Some(utc_timestamp(1_741_208_400)),
            ..Default::default()
        })
        .await
        .expect("active_at query should succeed");
    assert!(at_21.items.is_empty());

    let cleanup_19 = sink
        .expire_active_incidents(utc_timestamp(1_741_201_200))
        .await
        .expect("cleanup before remaining end should succeed");
    assert_eq!(cleanup_19.expired_count, 0);
    let stored = fetch_incident(
        &sink,
        TestIncidentKey {
            office: "KOAX",
            phenomena: "FF",
            significance: "W",
            etn,
        },
    )
    .await
    .unwrap();
    assert_eq!(stored.current_status, "active");

    let cleanup_21 = sink
        .expire_active_incidents(utc_timestamp(1_741_208_400))
        .await
        .expect("cleanup after remaining end should succeed");
    assert_eq!(cleanup_21.expired_count, 1);
    assert_eq!(
        sink.get_incident(&key)
            .await
            .expect("incident query should succeed")
            .expect("expired incident should remain")
            .current_status,
        "expired"
    );
    let expired_rows = area_rows(&sink, &key).await;
    assert!(expired_rows.iter().all(|row| row.source_status == "active"));
    assert_eq!(
        sink.get_incident(&open_key)
            .await
            .expect("open incident query should succeed")
            .expect("open incident should remain")
            .current_status,
        "active"
    );

    cleanup_rows(&sink, &names, &[]).await;
}
