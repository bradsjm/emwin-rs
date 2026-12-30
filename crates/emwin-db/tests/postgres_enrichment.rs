//! Shadow classifications must never affect the ownership or lifetime of source records.
//! Only a real archive detects a stale release or a preview that loses earlier warning evidence.
//! Worker tests cannot compare candidate decisions with the published map and incident queries.
mod common;
use chrono::Utc;
use common::{cleanup_rows, connect_test_sink, persist_metadata, sample_case};
use emwin_db::{
    EnrichmentFailure, EnrichmentOps, EnrichmentResult, EnrichmentRevision, PersistError,
    PostgresConfig,
};
use serde_json::json;
use std::collections::BTreeMap;

async fn operator() -> EnrichmentOps {
    EnrichmentOps::connect(&PostgresConfig::new(common::test_database_url().unwrap()))
        .await
        .unwrap()
}

fn candidate(profile: &str, topic: &str, pack: &str) -> EnrichmentRevision {
    EnrichmentRevision::new(
        profile.into(),
        topic.into(),
        "test-model".into(),
        pack.repeat(64),
    )
    .unwrap()
}

fn result(results: serde_json::Value) -> EnrichmentResult {
    EnrichmentResult {
        input_sha256: "input".into(),
        returned_model: "test-model".into(),
        input_tokens: 10,
        output_tokens: 3,
        results,
    }
}

#[tokio::test]
async fn concurrent_claims_do_not_confuse_contention_with_idle() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let since = Utc::now();
    let file = "JEV-CONTENTION.txt";
    cleanup_rows(&sink, &[file], &[]).await;
    let metadata = emwin_db::build_completed_file_metadata(
        file,
        1374623640,
        emwin_service::SourceKind::Qbt,
        include_bytes!("../../emwin-parser/tests/fixtures/products/specialized/lsr/LSR-LSR.txt"),
    );
    let id = persist_metadata(&sink, metadata).await;
    let packs = BTreeMap::from([("lsr-v1".to_owned(), "pack".to_owned())]);
    let claim = || sink.claim_enrichment(since, "test-model", &packs);
    let (a, b) = tokio::join!(claim(), claim());
    let mut claims = [a.unwrap().unwrap(), b.unwrap().unwrap()]
        .map(|c| (c.product_id, c.source_index, c.attempt));
    claims.sort();
    assert_eq!(claims, [(id, 0, 1), (id, 1, 1)]);
    cleanup_rows(&sink, &[file], &[]).await;
}

#[tokio::test]
async fn generation_and_attempt_fence_every_outcome() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let case = sample_case();
    let mut m = case.metadata;
    let filename = m.filename.clone();
    cleanup_rows(&sink, &[&filename], &[case.incident_key]).await;
    let since = Utc::now();
    let id = persist_metadata(&sink, m.clone()).await;
    let packs = BTreeMap::from([("ff-w-v1".to_owned(), "pack".to_owned())]);
    let claim = || sink.claim_enrichment(since, "test-model", &packs);
    let (a, b) = tokio::join!(claim(), claim());
    let mut both = [a.unwrap(), b.unwrap()].into_iter().flatten();
    let first = both.next().expect("exactly one eligible subject");
    assert!(both.next().is_none());
    assert_eq!(first.product_id, id);
    assert_eq!(first.subject[0][1], "FF");
    let expire = || {
        sqlx::query("UPDATE enrichment_results SET lease_until=now() WHERE product_id=$1 AND state='running'").bind(id)
    };
    expire().execute(&sink.pool()).await.unwrap();
    assert!(
        !sink
            .finish_enrichment(&first, result(json!({})))
            .await
            .unwrap()
    );
    let second = claim().await.unwrap().unwrap();
    assert_eq!(second.attempt, 2);
    assert!(
        !sink
            .fail_enrichment(&first, EnrichmentFailure::Skip("old"))
            .await
            .unwrap()
    );
    assert!(
        sink.finish_enrichment(&second, result(json!({})))
            .await
            .unwrap()
    );
    assert_eq!(persist_metadata(&sink, m.clone()).await, id);
    assert!(claim().await.unwrap().is_none());
    m.content_sha256 = "changed".into();
    assert_eq!(persist_metadata(&sink, m.clone()).await, id);
    let replaced = claim().await.unwrap().unwrap();
    assert_eq!(replaced.attempt, 1);
    sqlx::query("UPDATE products SET product_json='{}' WHERE id=$1")
        .bind(id)
        .execute(&sink.pool())
        .await
        .unwrap();
    persist_metadata(&sink, m.clone()).await;
    assert!(
        !sink
            .finish_enrichment(&replaced, result(json!({})))
            .await
            .unwrap()
    );
    for attempt in 1..=4 {
        let c = claim().await.unwrap().unwrap();
        assert_eq!(c.attempt, attempt);
        if attempt == 1 {
            assert!(
                sink.fail_enrichment(&c, EnrichmentFailure::Retry("timeout", 0))
                    .await
                    .unwrap()
            );
        } else {
            expire().execute(&sink.pool()).await.unwrap();
        }
    }
    assert!(claim().await.unwrap().is_none());
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT state FROM enrichment_results WHERE product_id=$1 ORDER BY enrichment_generation DESC LIMIT 1").bind(id).fetch_one(&sink.pool()).await.unwrap(),"failed");
    m.product.body = None;
    persist_metadata(&sink, m).await;
    assert!(claim().await.unwrap().is_none());
    cleanup_rows(&sink, &[&filename], &[case.incident_key]).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM enrichment_results WHERE product_id=$1")
            .bind(id)
            .fetch_one(&sink.pool())
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn compare_source_pages_and_late_evidence() {
    use common::{build_vtec_metadata, vtec_line};
    use emwin_service::{IncidentKey, IncidentProductsQuery, NarrativeChange as C};
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let names = [
        "JEV-N.TXT",
        "JEV-A.TXT",
        "JEV-B.TXT",
        "JEV-C.TXT",
        "JEV-D.TXT",
        "JEV-E.TXT",
        "JEV-F.TXT",
        "JEV-G.TXT",
        "JEV-H.TXT",
    ];
    cleanup_rows(&sink, &names, &[]).await;
    let key = IncidentKey {
        office: "KOAX".into(),
        phenomena: "FF".into(),
        significance: "W".into(),
        etn: 4352,
        event_year: 2025,
    };
    let rows = [
        ("NEW", "NEC001>002-051800-", 0, "not_mentioned"),
        ("CON", "NEC001>002-051800-", 10, "affirmed"),
        ("CON", "NEC001>002-051800-", 20, "not_mentioned"),
        ("CON", "NEC001>002-051800-", 30, "not_mentioned"),
        ("CON", "NEC001>003-051800-", 30, "affirmed"),
        ("CAN", "NEC001-051800-", 40, "explicitly_ended"),
        ("CON", "NEC002-051800-", 50, "unknown"),
        ("CON", "NEC002-051800-", 60, "affirmed"),
        ("CON", "NEC002-051800-", 30000, "affirmed"),
    ];
    let mut ids = [0; 9];
    for i in [8usize, 7, 6, 5, 3, 4, 2, 0, 1] {
        let (action, area, offset, value) = rows[i];
        let m = build_vtec_metadata(
            names[i],
            1741175200 + offset,
            area,
            &[vtec_line(
                'O',
                action,
                key.etn,
                "250305T1200Z",
                "250305T1800Z",
            )],
        );
        let id = persist_metadata(&sink, m).await;
        ids[i] = id;
        let result = json!({"rescues":{"value":value,"answer":{"choice":if value=="not_mentioned"{"none"}else{value},"outlook":"private-forecast"},"selection":{"choice":"p003"},"evidence":{"paragraph_id":"p003","text":format!("Source {i}"),"selection_score":0.97,"verification_score":0.95},"score":0.95}});
        sqlx::query("INSERT INTO enrichment_results(product_id,enrichment_generation,content_sha256,profile,source_index,model,pack_sha256,state,attempts,input_sha256,returned_model,input_tokens,output_tokens,completed_at,result_json)
        SELECT id,enrichment_generation,content_sha256,'ff-w-v1',0,'test-model',repeat('a',64),'complete',1,'input','test-model',5,3,now(),$2 FROM products WHERE id=$1").bind(id).bind(result).execute(&sink.pool()).await.unwrap();
    }
    let all = || {
        sink.list_incident_products(
            &key,
            IncidentProductsQuery {
                limit: 100,
                cursor: None,
            },
        )
    };
    assert!(
        all()
            .await
            .unwrap()
            .items
            .iter()
            .all(|item| item.warning_evolution.is_empty())
    );
    let ops = operator().await;
    let target = candidate("ff-w-v1", "rescues", "a");
    let preview = async |revision: &EnrichmentRevision| {
        let mut cursor = None;
        let mut previews = BTreeMap::new();
        loop {
            let page = ops.review(revision, 2, cursor.as_deref()).await.unwrap();
            assert!(
                !serde_json::to_string(&page)
                    .unwrap()
                    .contains("private-forecast")
            );
            for item in page.items {
                assert_eq!(item.incident.as_ref(), Some(&key));
                previews.insert(item.product_id, item.warning_evolution);
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        previews
    };
    let previews = preview(&target).await;
    assert_eq!(previews.len(), 9);
    assert!(
        all()
            .await
            .unwrap()
            .items
            .iter()
            .all(|i| i.warning_evolution.is_empty())
    );
    ops.publish(&target).await.unwrap();
    let items = all().await.unwrap().items;
    assert_eq!(items.len(), 9);
    for item in &items {
        assert_eq!(previews[&item.product_id], item.warning_evolution);
    }
    let events = |i: usize| &items[i].warning_evolution;
    assert!(events(0).is_empty());
    assert_eq!(events(1)[0].change, C::Introduced);
    assert_eq!(events(1)[0].ugc_codes, ["NEC001", "NEC002"]);
    assert_eq!(events(2)[0].change, C::Omitted);
    assert!(events(2)[0].current_evidence.is_none());
    assert!(events(3).is_empty());
    assert_eq!(events(4)[0].change, C::Repeated);
    assert_eq!(
        events(4)[0].previous_evidence.as_ref().unwrap().product_id,
        ids[1]
    );
    assert_eq!(events(4)[1].change, C::FirstSeen);
    assert!(events(4)[1].history_incomplete);
    assert_eq!(events(5)[0].change, C::ExplicitlyEnded);
    assert_eq!(events(5)[0].ugc_codes, ["NEC001"]);
    assert!(events(6).is_empty());
    for i in [7, 8] {
        assert!(events(i)[0].history_incomplete);
        assert_eq!(events(i)[0].change, C::FirstSeen);
    }
    // A weak predecessor is still reviewable, but cannot establish a known absence.
    sqlx::query("UPDATE enrichment_results SET result_json=jsonb_set(result_json,'{rescues,score}','0.89') WHERE product_id=$1")
        .bind(ids[0]).execute(&sink.pool()).await.unwrap();
    let weak = all().await.unwrap().items;
    assert_eq!(weak[1].warning_evolution[0].change, C::FirstSeen);
    assert!(weak[1].warning_evolution[0].history_incomplete);
    let previews = preview(&target).await;
    assert_eq!(previews[&ids[1]], weak[1].warning_evolution);

    // Forecast-only wording is a known baseline for observed flooding, never a withdrawal.
    sqlx::query("UPDATE enrichment_results SET result_json = jsonb_build_object('flooding',result_json->'rescues') WHERE product_id = ANY($1)")
        .bind(&ids[..]).execute(&sink.pool()).await.unwrap();
    sqlx::query("UPDATE enrichment_publications SET topic='flooding' WHERE profile='ff-w-v1' AND model='test-model'")
        .execute(&sink.pool()).await.unwrap();
    for (i, value) in [(0, "conditional"), (2, "anticipated")] {
        let forecast = json!({"flooding":{"value":value,"answer":{"choice":value,"confidence":0.90},"score":0.90}});
        sqlx::query("UPDATE enrichment_results SET result_json=$2 WHERE product_id=$1")
            .bind(ids[i])
            .bind(forecast)
            .execute(&sink.pool())
            .await
            .unwrap();
    }
    let items = all().await.unwrap().items;
    assert!(items[0].warning_evolution.is_empty());
    assert_eq!(items[1].warning_evolution[0].change, C::Introduced);
    assert_eq!(items[2].warning_evolution[0].change, C::Omitted);
    assert_eq!(items[4].warning_evolution[0].change, C::Repeated);
    let flooding = candidate("ff-w-v1", "flooding", "a");
    let previews = preview(&flooding).await;
    assert_eq!(previews[&ids[1]], items[1].warning_evolution);
    assert_eq!(previews[&ids[2]], items[2].warning_evolution);
    let mut cursor = None;
    for item in &items {
        let page = sink
            .list_incident_products(&key, IncidentProductsQuery { limit: 1, cursor })
            .await
            .unwrap();
        assert_eq!(&page.items[0], item);
        cursor = page.next_cursor;
    }
    assert!(cursor.is_none());
    sqlx::query("UPDATE products SET enrichment_generation=enrichment_generation+1 WHERE id=$1")
        .bind(ids[1])
        .execute(&sink.pool())
        .await
        .unwrap();
    let corrected = all().await.unwrap().items;
    assert!(corrected[2].warning_evolution.is_empty());
    assert_eq!(corrected[4].warning_evolution[0].change, C::Introduced);
    assert!(!corrected[4].warning_evolution[0].history_incomplete);
    assert!(
        corrected[4].warning_evolution[0]
            .previous_evidence
            .is_none()
    );
    // The superseded subject must disappear from both the preview and its successors' evidence.
    let previews = preview(&flooding).await;
    assert!(!previews.contains_key(&ids[1]));
    assert_eq!(previews[&ids[2]], corrected[2].warning_evolution);
    assert_eq!(previews[&ids[4]], corrected[4].warning_evolution);
    sqlx::query(
        "DELETE FROM enrichment_publications WHERE model='test-model' AND profile='ff-w-v1'",
    )
    .execute(&sink.pool())
    .await
    .unwrap();
    assert!(
        all()
            .await
            .unwrap()
            .items
            .iter()
            .all(|item| item.warning_evolution.is_empty())
    );
    cleanup_rows(&sink, &names, &[]).await;
}

#[tokio::test]
async fn review_and_release_only_the_selected_current_revision() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let ops = operator().await;
    let file = "JEV-OPS.TXT";
    cleanup_rows(&sink, &[file], &[]).await;
    let id = persist_metadata(
        &sink,
        emwin_db::build_completed_file_metadata(
            file,
            1374623640,
            emwin_service::SourceKind::Qbt,
            include_bytes!(
                "../../emwin-parser/tests/fixtures/products/specialized/lsr/LSR-LSR.txt"
            ),
        ),
    )
    .await;
    let old = candidate("lsr-v1", "road_condition", "b");
    let current = candidate("lsr-v1", "road_condition", "c");
    assert!(matches!(
        ops.publish(&old).await,
        Err(PersistError::InvalidRequest(_))
    ));
    let negative = json!({"answer":{"noul":0.01},"value":"negative","score":0.01});
    let yes = json!({"answer":{"noul":0.98},"value":"affirmed","score":0.98});
    let legacy = json!({"road_condition":{"answer":{"choice":"obstructed","confidence":0.95},"value":"obstructed","score":0.95}});
    let road = json!({"road_water":yes,"road_closed":negative,"road_obstructed":yes,
        "road_hazardous_surface":{"answer":{"noul":0.56},"value":"unknown","score":0.56},"road_impact":yes});
    for (pack, index, findings) in [("b", 5, legacy), ("c", 4, road.clone()), ("c", 5, road)] {
        sqlx::query("INSERT INTO enrichment_results(product_id,enrichment_generation,content_sha256,profile,source_index,model,pack_sha256,state,attempts,input_sha256,returned_model,input_tokens,output_tokens,completed_at,result_json)
          SELECT id,enrichment_generation,content_sha256,'lsr-v1',$2,'test-model',repeat($3,64),'complete',1,'input','test-model',5,3,now(),$4 FROM products WHERE id=$1")
          .bind(id).bind(index).bind(pack).bind(findings).execute(&sink.pool()).await.unwrap();
    }
    let first = ops.review(&current, 1, None).await.unwrap();
    assert_eq!(
        first.items[0].remark.as_deref(),
        Some("DELAYED REPORT FROM JULY 22.")
    );
    let second = ops
        .review(&current, 1, Some(&first.next_cursor.unwrap()))
        .await
        .unwrap();
    assert!(second.next_cursor.is_none());
    assert_eq!(second.items[0].source_index, 5);
    assert_eq!(
        second.items[0].findings["road_hazardous_surface"]["value"],
        "unknown"
    );
    assert_eq!(second.items[0].findings["road_closed"]["value"], "negative");
    assert_eq!(second.items[0].findings.as_object().unwrap().len(), 4);
    assert_eq!(
        ops.review(&old, 1, None).await.unwrap().items[0].findings["road_condition"]["value"],
        "obstructed"
    );
    ops.publish(&old).await.unwrap();
    assert!(matches!(
        ops.publish(&current).await,
        Err(PersistError::InvalidRequest(_))
    ));
    ops.withdraw(&old).await.unwrap();
    ops.publish(&current).await.unwrap();
    assert!(matches!(
        ops.withdraw(&old).await,
        Err(PersistError::InvalidRequest(_))
    ));
    let coverage = ops
        .status()
        .await
        .unwrap()
        .into_iter()
        .find(|x| x.pack_sha256 == "c".repeat(64))
        .unwrap();
    assert_eq!(coverage.published_topics, ["road_condition"]);
    assert_eq!(coverage.complete, 2);
    assert_eq!(coverage.outcomes["road_water"]["affirmed"], 2);
    assert!(!coverage.outcomes.contains_key("road_impact"));
    assert_eq!(
        sink.get_archived_product(id)
            .await
            .unwrap()
            .unwrap()
            .lsr_enrichment
            .len(),
        4
    );
    sqlx::query("UPDATE products SET enrichment_generation=enrichment_generation+1 WHERE id=$1")
        .bind(id)
        .execute(&sink.pool())
        .await
        .unwrap();
    assert!(
        ops.review(&current, 10, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let stale = ops
        .status()
        .await
        .unwrap()
        .into_iter()
        .find(|x| x.pack_sha256 == "c".repeat(64))
        .unwrap();
    assert_eq!(stale.complete, 0);
    assert_eq!(stale.published_topics, ["road_condition"]);
    ops.withdraw(&current).await.unwrap();
    assert!(matches!(
        ops.publish(&current).await,
        Err(PersistError::InvalidRequest(_))
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM enrichment_results WHERE product_id=$1")
            .bind(id)
            .fetch_one(&sink.pool())
            .await
            .unwrap(),
        3
    );
    cleanup_rows(&sink, &[file], &[]).await;
}

#[tokio::test]
async fn publication_preserves_report_identity_and_filters_before_limit() {
    use common::utc_timestamp;
    use emwin_service::{LsrLabel, SituationLayer, SituationLayerQuery, SourceKind};
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let filename = "JEV-LSRDMX.TXT";
    cleanup_rows(&sink, &[filename], &[]).await;
    let end = 1374623640;
    let m = emwin_db::build_completed_file_metadata(
        filename,
        end,
        SourceKind::Qbt,
        include_bytes!("../../emwin-parser/tests/fixtures/products/specialized/lsr/LSR-LSR.txt"),
    );
    let id = persist_metadata(&sink, m).await;
    let detail = || sink.get_archived_product(id);
    let raw = detail().await.unwrap().unwrap();
    let q = SituationLayerQuery::new(
        SituationLayer::Lsr,
        utc_timestamp(end),
        None,
        Some(utc_timestamp(end - 172800)),
        None,
        None,
        None,
    )
    .unwrap();
    let all = sink.list_situation_layer(q).await.unwrap();
    assert!(all.len() > 5);
    let query = SituationLayerQuery { limit: 1, ..q }
        .with_lsr_label(Some(LsrLabel::RoadObstructed))
        .unwrap();
    let result = json!({"tree_damage":{"value":"affirmed","answer":{"type":"noul","noul":0.99},"score":0.99},
        "road_condition":{"value":"obstructed","answer":{"type":"choice","choice":"obstructed","confidence":0.91},"score":0.91},
        "human_harm":{"value":"affirmed","answer":{},"score":"bad"}});
    sqlx::query("INSERT INTO enrichment_results(product_id,enrichment_generation,content_sha256,profile,source_index,model,pack_sha256,state,attempts,input_sha256,returned_model,input_tokens,output_tokens,completed_at,result_json)
        SELECT id,enrichment_generation,content_sha256,'lsr-v1',5,'test-model','test-pack','complete',1,'input','test-model',5,3,now(),$2 FROM products WHERE id=$1").bind(id).bind(result).execute(&sink.pool()).await.unwrap();
    assert_eq!(detail().await.unwrap().unwrap(), raw);
    assert!(sink.list_situation_layer(query).await.unwrap().is_empty());
    sqlx::query("INSERT INTO enrichment_publications SELECT 'lsr-v1',topic,'test-model','test-pack' FROM unnest(ARRAY['tree_damage','road_condition','human_harm']) topic").execute(&sink.pool()).await.unwrap();
    let found = detail().await.unwrap().unwrap();
    assert_eq!(found.product_json, raw.product_json);
    assert_eq!(found.lsr_enrichment.len(), 2);
    assert_eq!(found.lsr_enrichment[0].source_index, 5);
    let published = sink.list_situation_layer(q).await.unwrap();
    assert_eq!(published.len(), all.len());
    assert_eq!(
        published
            .iter()
            .filter(|f| f.weather.get("lsr_labels").is_some())
            .count(),
        1
    );
    let selected = sink.list_situation_layer(query).await.unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, format!("lsr_bulletin:{id}:5"));
    assert_eq!(
        selected[0].weather["lsr_labels"],
        json!(["road_obstructed", "tree_damage"])
    );
    // One road publication enables all verified subtypes without leaking the shadow score.
    let independent = json!({
        "road_impact":{"value":"affirmed","answer":{"type":"noul","noul":0.98},"score":0.98},
        "road_closed":{"value":"affirmed","answer":{"type":"noul","noul":0.899},"score":0.899},
        "road_obstructed":{"value":"affirmed","answer":{"type":"noul","noul":0.90},"score":0.90},
        "road_water":{"value":"affirmed","answer":{"type":"noul","noul":0.99},"score":0.99},
        "road_hazardous_surface":{"value":"affirmed","answer":{"type":"noul","noul":0.1},"score":0.99}
    });
    sqlx::query(
        "UPDATE enrichment_results SET pack_sha256='v4-pack',result_json=$2 WHERE product_id=$1",
    )
    .bind(id)
    .bind(independent)
    .execute(&sink.pool())
    .await
    .unwrap();
    assert_eq!(detail().await.unwrap().unwrap(), raw);
    sqlx::query("UPDATE enrichment_publications SET pack_sha256='v4-pack' WHERE profile='lsr-v1' AND topic='road_condition' AND model='test-model'")
        .execute(&sink.pool()).await.unwrap();
    let multi = detail().await.unwrap().unwrap();
    assert_eq!(multi.lsr_enrichment.len(), 2);
    assert_eq!(multi.lsr_enrichment[0].confidence_percent, 90);
    assert_eq!(multi.lsr_enrichment[1].confidence_percent, 99);
    for label in [LsrLabel::RoadObstructed, LsrLabel::RoadWater] {
        let selected = sink
            .list_situation_layer(query.with_lsr_label(Some(label)).unwrap())
            .await
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, format!("lsr_bulletin:{id}:5"));
        assert_eq!(
            selected[0].weather["lsr_labels"],
            json!(["road_obstructed", "road_water"])
        );
    }
    sqlx::query(
        "DELETE FROM enrichment_publications WHERE model='test-model' AND profile='lsr-v1'",
    )
    .execute(&sink.pool())
    .await
    .unwrap();
    assert_eq!(detail().await.unwrap().unwrap(), raw);
    let after = sink.list_situation_layer(q).await.unwrap();
    assert!(
        after
            .iter()
            .map(|f| (&f.id, &f.weather))
            .eq(all.iter().map(|f| (&f.id, &f.weather)))
    );
    cleanup_rows(&sink, &[filename], &[]).await;
}
