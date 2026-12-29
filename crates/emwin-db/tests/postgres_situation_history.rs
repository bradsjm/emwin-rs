//! A mutable projection hides cancellations and replaced geometry at earlier cutoffs.
//! Exercise the database queries with multiple segments and repeated observations: a single
//! feature cannot expose cross-segment joins, duplicate counts or incorrect viewport clipping.
mod common;

use common::{
    build_vtec_metadata, cleanup_rows, connect_test_sink, persist_metadata, utc_timestamp,
    vtec_line,
};
use emwin_service::{
    SituationBounds, SituationHotspotsQuery, SituationLayer, SituationLayerQuery,
    SituationSummaryQuery,
};

#[tokio::test]
async fn situation_uses_matching_segments_at_the_cutoff_and_counts_activity_once() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "SIT-NEW.TXT",
        "SIT-CON.TXT",
        "SIT-CAN.TXT",
        "SIT-WATCH.TXT",
        "SIT-LSR.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let time = 1741179600;
    let mut ids = Vec::new();
    for (i, action) in ["NEW", "CON", "CAN", "NEW", "NEW"].into_iter().enumerate() {
        let mut vtec = vtec_line(
            if i == 4 { 'T' } else { 'O' },
            action,
            8561,
            "250305T1200Z",
            "250305T1800Z",
        );
        if i == 3 {
            vtec = vtec.replace(".W.", ".A.");
        }
        let id = persist_metadata(
            &sink,
            build_vtec_metadata(
                names[i],
                time + [0, 60, 120, 0, 0][i],
                "NEC001-051800-",
                &[vtec],
            ),
        )
        .await;
        ids.push(id);
        sqlx::query("UPDATE products SET states=ARRAY['NE','IA'],office_code='KOAX' WHERE id=$1")
            .bind(id)
            .execute(&sink.pool())
            .await
            .unwrap();
        if i == 4 {
            continue;
        }
        // An unrelated segment has geometry in a different region. The continuation has none of its own.
        sqlx::query("INSERT INTO product_polygons(product_id,segment_index,polygon_index,polygon_wkt,polygon_geom)
            SELECT product_id,segment_index+1,0,'other',ST_MakeEnvelope(-80,30,-79,31,4326) FROM product_vtec WHERE product_id=$1")
            .bind(id).execute(&sink.pool()).await.unwrap();
        if i != 1 {
            sqlx::query("INSERT INTO product_polygons(product_id,segment_index,polygon_index,polygon_wkt,polygon_geom)
                SELECT product_id,segment_index,n,'local',ST_MakeEnvelope(-97,40,-95,42,4326) FROM product_vtec,generate_series(1,2) n WHERE product_id=$1")
                .bind(id).execute(&sink.pool()).await.unwrap();
        }
    }
    sqlx::query("UPDATE products SET family='lsr_bulletin' WHERE id=$1")
        .bind(ids[4])
        .execute(&sink.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO product_search_points(product_id,source_kind,source_index,observed_at,report_state,latitude,longitude,point_geom)
        SELECT $1,'lsr',n,to_timestamp(1741179600),'NE',41.41,-96.11,ST_SetSRID(ST_Point(-96.11,41.41),4326) FROM generate_series(1,2) n")
        .bind(ids[4]).execute(&sink.pool()).await.unwrap();
    sqlx::query(
        "INSERT INTO product_wind_hail(product_id,segment_index,entry_index,kind,numeric_value,units,guaranteed_lower_bound)
         SELECT product_id,segment_index,n,kind,value,units,bound FROM product_vtec
         JOIN (VALUES ($1::bigint,0,'max_wind_gust',70,'MPH',70),($1,1,'legacy_hail',2,'IN',2),
            ($2,0,'legacy_wind',61,'KTS',70.197519),($3,0,'max_hail_size',2,'IN',2),
            ($4,0,'legacy_wind',80,'unknown',NULL)) AS tags(pid,n,kind,value,units,bound) ON pid=product_id",
    )
    .bind(ids[0])
    .bind(ids[3])
    .bind(ids[2])
    .bind(ids[1])
    .execute(&sink.pool())
    .await
    .unwrap();
    let bounds =
        SituationBounds::parse(Some(-96.111), Some(41.409), Some(-96.109), Some(41.411)).unwrap();
    let layer = |kind, delta, b| {
        SituationLayerQuery::new(kind, utc_timestamp(time + delta), None, None, None, b, None)
            .unwrap()
    };
    for kind in [SituationLayer::Warnings, SituationLayer::Watches] {
        let features = sink
            .list_situation_layer(layer(kind, 0, bounds))
            .await
            .unwrap();
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].geometry["type"], "Polygon");
        assert_eq!(features[0].incident.as_ref().unwrap().event_year, 2025);
    }
    for (start, end, target) in [(-1, 0, "entered"), (0, 59, "remaining"), (0, 120, "left")] {
        let point = sink
            .get_point_context(
                emwin_service::PointContextQuery::new(
                    40.,
                    -97.,
                    utc_timestamp(time + end),
                    Some(
                        utc_timestamp(time)
                            .checked_add_signed(chrono::Duration::seconds(start))
                            .unwrap(),
                    ),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        let keys = match target {
            "entered" => point.entered,
            "remaining" => point.remaining,
            _ => point.left,
        };
        assert!(keys.iter().any(|k| k.etn == 8561), "{target}");
    }
    let far = SituationBounds::parse(Some(-80.), Some(30.), Some(-79.), Some(31.)).unwrap();
    let continued = sink
        .list_situation_layer(layer(SituationLayer::Warnings, 60, None))
        .await
        .unwrap();
    assert_eq!(continued.len(), 1);
    assert_eq!(
        continued[0].weather["geometry_sources"],
        serde_json::json!(["administrative"])
    );
    for (delta, b) in [(0, far), (60, bounds), (120, None)] {
        assert!(
            sink.list_situation_layer(layer(SituationLayer::Warnings, delta, b))
                .await
                .unwrap()
                .is_empty()
        );
    }
    let summary = |delta, b| {
        SituationSummaryQuery::new(
            b,
            Some(" koax ".into()),
            Some(" ne ".into()),
            utc_timestamp(time + delta),
            None,
            None,
        )
        .unwrap()
    };
    let before = sink.get_situation_summary(summary(60, None)).await.unwrap();
    assert_eq!(
        (
            before.active_incident_count,
            before.active_watch_count,
            before.new_incident_count,
            before.updated_incident_count
        ),
        (2, 1, 2, 1)
    );
    let after = sink
        .get_situation_summary(summary(120, bounds))
        .await
        .unwrap();
    assert_eq!(
        (
            after.active_incident_count,
            after.new_incident_count,
            after.updated_incident_count,
            after.lsr_count,
            after.severe_threshold_count
        ),
        (1, 2, 1, 2, 3)
    );
    assert_eq!(after.top_offices[0].count, 2);
    assert_eq!(
        after
            .top_states
            .iter()
            .map(|s| (s.value.as_str(), s.count))
            .collect::<Vec<_>>(),
        [("NE", 2)]
    );
    assert_eq!(after.active_incidents_by_phenomena[0].value, "FF");
    let hotspots = sink
        .list_situation_hotspots(
            SituationHotspotsQuery::new(bounds, None, utc_timestamp(time + 120), None, None)
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hotspots.len(), 1);
    let cell = &hotspots[0];
    assert_eq!(
        (
            cell.active_incident_count,
            cell.updated_incident_count,
            cell.warning_product_count,
            cell.lsr_count,
            cell.severe_threshold_count
        ),
        (1, 1, 2, 2, 3)
    );
    assert_eq!(cell.geometry["type"], "Polygon");
    let empty = sink.get_situation_summary(summary(120, far)).await.unwrap();
    assert!(empty.top_offices.is_empty());
    assert_eq!(empty.severe_threshold_count, 0);
    assert_eq!(
        (empty.active_incident_count, empty.updated_incident_count),
        (0, 0)
    );
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn context_requires_verified_ids_or_compatible_independent_motion() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "CTX-A.TXT",
        "CTX-B.TXT",
        "CTX-C.TXT",
        "CTX-D.TXT",
        "CTX-E.TXT",
        "CTX-F.TXT",
        "CTX-G.TXT",
        "CTX-H.TXT",
        "CTX-I.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let time = 1741352400;
    let key = |ph: &str, etn| emwin_service::IncidentKey {
        office: "KOAX".into(),
        phenomena: ph.into(),
        significance: "W".into(),
        etn,
        event_year: 2025,
    };
    for (i, name) in names.iter().enumerate() {
        let office = if i == 1 { "KDMX" } else { "KOAX" };
        let ph = if i < 6 { "TO" } else { "HU" };
        let v = vtec_line('O', "NEW", 8710 + i as i64, "250307T1200Z", "250307T1800Z")
            .replace("KOAX.FF", &format!("{office}.{ph}"));
        let t = time + if i == 0 { 0 } else { 600 };
        let id =
            persist_metadata(&sink, build_vtec_metadata(name, t, "NEC001-071800-", &[v])).await;
        if i >= 6 {
            sqlx::query("UPDATE incident_area_history SET cyclone_id=$1,cyclone_name='Alpha' WHERE product_id=$2")
               .bind(if i==8 {"AL022025"}else{"AL012025"}).bind(id).execute(&sink.pool()).await.unwrap();
            continue;
        }
        sqlx::query("INSERT INTO product_polygons(product_id,segment_index,polygon_index,polygon_wkt,polygon_geom)
            SELECT product_id,segment_index,0,'test',ST_MakeEnvelope(-97,40,-95,42,4326) FROM product_vtec WHERE product_id=$1")
            .bind(id).execute(&sink.pool()).await.unwrap();
        if i == 5 {
            continue;
        }
        sqlx::query("INSERT INTO product_time_mot_loc(product_id,segment_index,entry_index,time_utc,direction_degrees,speed_kt,path_wkt,path_geom)
            SELECT product_id,segment_index,0,$2,$3,40,'test',ST_SetSRID(ST_Point($4,41),4326) FROM product_vtec WHERE product_id=$1")
            .bind(id).bind(utc_timestamp(t)).bind(if i==3 {90}else{270}).bind(match i{0=>-96.5,4=>-95.7,_=>-96.35}).execute(&sink.pool()).await.unwrap();
    }
    let k = key("TO", 8710);
    assert!(
        sink.get_incident_context(&k, utc_timestamp(time - 1))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        sink.get_incident_context(&k, utc_timestamp(time))
            .await
            .unwrap()
            .unwrap()
            .possible_links
            .is_empty()
    );
    let ctx = sink
        .get_incident_context(&k, utc_timestamp(time + 600))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ctx.possible_links
            .iter()
            .map(|l| l.incident.etn)
            .collect::<Vec<_>>(),
        vec![8711, 8712]
    );
    assert_eq!(ctx.possible_links[0].incident.office, "KDMX");
    assert_eq!(ctx.timeline.len(), 1);
    let ctx = sink
        .get_incident_context(&key("HU", 8716), utc_timestamp(time + 600))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ctx.timeline
            .iter()
            .map(|t| t.incident.etn)
            .collect::<Vec<_>>(),
        vec![8716, 8717]
    );
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn point_coverage_preserves_surviving_overlap_and_clipping_uncertainty() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "PNT-NEW.TXT",
        "PNT-OTHER.TXT",
        "PNT-CAN.TXT",
        "PNT-UNKNOWN.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let time = 1741352400;
    for (i, (etn, code)) in [
        (8801, "NEC001-003-071800-"),
        (8802, "NEC001-071800-"),
        (8801, "NEC001-071800-"),
        (8803, "NEC999-071800-"),
    ]
    .into_iter()
    .enumerate()
    {
        let v = vtec_line(
            'O',
            if i == 2 { "CAN" } else { "NEW" },
            etn,
            "250307T1200Z",
            "250307T1800Z",
        );
        let id = persist_metadata(
            &sink,
            build_vtec_metadata(names[i], time + if i < 2 { 0 } else { 60 }, code, &[v]),
        )
        .await;
        if i < 2 {
            sqlx::query("INSERT INTO product_polygons(product_id,segment_index,polygon_index,polygon_wkt,polygon_geom)
                SELECT product_id,segment_index,0,'test',ST_MakeEnvelope(-100,39,-95,44,4326) FROM product_vtec WHERE product_id=$1")
                .bind(id).execute(&sink.pool()).await.unwrap();
        }
    }
    let point = sink
        .get_point_context(
            emwin_service::PointContextQuery::new(
                40.5,
                -98.5,
                utc_timestamp(time + 60),
                Some(utc_timestamp(time)),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(point.left.iter().any(|k| k.etn == 8801));
    assert!(point.remaining.iter().any(|k| k.etn == 8802));
    assert!(point.unknown.iter().any(|k| k.etn == 8803));
    cleanup_rows(&sink, &names, &[]).await;
}
